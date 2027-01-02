use super::*;
use write_fonts::FontBuilder;
use write_fonts::types::Tag;

/// A database with the bundled fonts only, none installed: what a host's index adds is its own.
pub(super) fn db() -> FontDb {
    FontDb::with_font_dirs(vec![])
}

/// Type set in `family` and `style` takes its face, as layout does ([`FontDb::style_face`]).
pub(super) fn draw(db: &FontDb, family: &str, style: &str) -> Option<Arc<FontFace>> {
    db.style_face(&vectorcraft_doc::CharStyle { font_family: family.into(), font_style: style.into(), ..Default::default() })
}

/// Every face type has asked for, taken.
pub(super) fn take(db: &FontDb) -> Vec<FaceRequest> {
    db.take_face_requests(usize::MAX)
}

/// The bundled Source Sans 3 Regular as the face `style` of `family` at `weight`, named as a host's
/// index names a face: its name table's family and style (IDs 1, 2, 4, 16 and 17), its PostScript
/// name the family and style without spaces, and its OS/2 weight class.
fn face(family: &str, style: &str, weight: u16) -> Vec<u8> {
    let full = format!("{family} {style}");
    let postscript = format!("{}-{}", family.replace(' ', ""), style.replace(' ', ""));
    renamed(&[(1, full.as_str()), (2, "Regular"), (4, &full), (6, &postscript), (16, family), (17, style)], weight)
}

/// The bundled Source Sans 3 Regular with the name records `records` (name ID, text) and the OS/2
/// weight class `weight`.
fn renamed(records: &[(u16, &str)], weight: u16) -> Vec<u8> {
    const BASE: &[u8] = include_bytes!("../../../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).unwrap();
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), crate::test_fonts::name_table(records).unwrap());
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if builder.contains(tag) {
            continue;
        }
        let mut data = font.table_data(r.tag()).unwrap().as_bytes().to_vec();
        if tag == Tag::new(b"OS/2") {
            // usWeightClass, at byte 4.
            data[4..6].copy_from_slice(&weight.to_be_bytes());
        }
        builder.add_raw(tag, data);
    }
    builder.build()
}

/// A file of a test's font index ([`index`]): its path, its bytes, and the weight its entry says
/// it has.
struct File<'a> {
    path: &'a str,
    bytes: &'a [u8],
    weight: u16,
}

/// A host's font index (RFC-0034) in craft-font-index format listing `families` (each its name and
/// upright files), their files at `https://fonts.test/{path}`.
fn index(families: &[(&str, &[File<'_>])]) -> Vec<u8> {
    let families: Vec<String> = families
        .iter()
        .map(|(family, files)| {
            let files: Vec<String> = files
                .iter()
                .map(|f| {
                    let (path, size, sha256, weight) = (f.path, f.bytes.len(), store::sha256_hex(f.bytes), f.weight);
                    format!(r#"{{"path": "{path}", "size": {size}, "sha256": "{sha256}", "style": "normal", "weight": {weight}}}"#)
                })
                .collect();
            format!(r#"{{"family": "{family}", "license": "OFL", "files": [{}]}}"#, files.join(", "))
        })
        .collect();
    format!(
        r#"{{"schema": 1, "version": "1.0", "source": "test-host", "commit": "0000000000000000000000000000000000000000",
            "source_info": {{"id": "test-host", "name": "A test's fonts", "file_urls": ["https://fonts.test/{{path}}"]}},
            "families": [{}]}}"#,
        families.join(", ")
    )
    .into_bytes()
}

/// An index of `family` with a Regular and a Bold file, and their bytes.
pub(super) fn two_styles(family: &str) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let (regular, bold) = (face(family, "Regular", 400), face(family, "Bold", 700));
    let index =
        index(&[(family, &[File { path: "f/Regular.ttf", bytes: &regular, weight: 400 }, File { path: "f/Bold.ttf", bytes: &bold, weight: 700 }])]);
    (index, regular, bold)
}

/// Where the face type set in `family` and `style` asks for is, once type asked for it.
fn state(db: &FontDb, family: &str, style: &str) -> Option<State> {
    let host = db.host();
    host.faces.get(&host.key_for(family, style)?).map(|(state, _)| *state)
}

/// A host's family is listed at once, but it is no available family until a face of it arrives
/// (RFC-0034 section 5.1). Listing it asks for nothing.
#[test]
fn a_host_family_is_listed_not_available() {
    let db = db();
    let (index, ..) = two_styles("Listed Fam 01");
    assert_eq!(db.set_host_indexes(vec![("page".into(), index)]).ok(), Some(vec!["Listed Fam 01".to_string()]));
    assert_eq!(&*db.host_families(), ["Listed Fam 01"]);
    assert!(!db.family_list().iter().any(|f| f == "Listed Fam 01"), "not available");
    assert!(!db.has_family("Listed Fam 01") && db.find_family("ListedFam01").is_none());
    assert!(take(&db).is_empty(), "listing fetches nothing");
}

/// Every lookup but the one where type takes its face asks for nothing (RFC-0034 section 2.3):
/// resolving, faces looked up, PostScript names and styles.
#[test]
fn only_type_set_in_a_host_family_asks_for_its_face() {
    let db = db();
    let (index, ..) = two_styles("Checked Fam 1");
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    assert!(db.resolve("Checked Fam 1", "Regular").is_some_and(|(_, m)| m == crate::FontMatch::Missing));
    assert!(db.face("Checked Fam 1", "Bold").is_some(), "the fallback face");
    assert!(db.find_postscript("CheckedFam1-Bold").is_none());
    let _ = db.styles("Checked Fam 1");
    assert!(take(&db).is_empty(), "nothing asked");
    draw(&db, "Checked Fam 1", "Regular");
    assert_eq!(state(&db, "Checked Fam 1", "Regular"), Some(State::Queued));
    let asked = take(&db);
    assert_eq!(asked.iter().map(|s| (s.family.as_str(), s.style.as_str())).collect::<Vec<_>>(), [("Checked Fam 1", "Regular")]);
    assert_eq!(state(&db, "Checked Fam 1", "Regular"), Some(State::Fetching(asked[0].take)));
}

/// Only the style asked for is fetched, exactly (RFC-0034 section 2.2): a style the index doesn't
/// list asks for none; one file is asked for once, whatever style name finds it.
#[test]
fn only_the_exact_style_is_asked_for() {
    let db = db();
    let (index, ..) = two_styles("Exact Fam 001");
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    draw(&db, "Exact Fam 001", "Black Italic");
    assert!(take(&db).is_empty(), "no nearer style is fetched");
    draw(&db, "Exact Fam 001", "Bold");
    let asked = take(&db);
    assert_eq!(asked.iter().map(|s| s.urls.clone()).collect::<Vec<_>>(), [vec!["https://fonts.test/f/Bold.ttf".to_string()]]);
    draw(&db, "Exact Fam 001", "700");
    assert!(take(&db).is_empty(), "the same file, asked for once");
}

/// A style a loaded face has is that face's: it asks for nothing.
#[test]
fn a_style_a_loaded_face_has_asks_for_nothing() {
    let db = db();
    let (index, regular, _) = two_styles("Loaded Fam 01");
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    assert!(db.add_font(regular) > 0);
    draw(&db, "Loaded Fam 01", "Regular");
    assert!(take(&db).is_empty(), "nothing to fetch");
    draw(&db, "Loaded Fam 01", "Bold");
    assert_eq!(take(&db).iter().map(|s| s.file.weight).collect::<Vec<_>>(), [700], "the style it lacks is");
}

/// The host takes at most as many faces as it has room for, in the order type asked; the rest
/// stay queued.
#[test]
fn the_host_takes_faces_in_order_as_it_has_room() {
    let db = db();
    let (index, ..) = two_styles("Room Fam 001");
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    draw(&db, "Room Fam 001", "Bold");
    draw(&db, "Room Fam 001", "Regular");
    assert_eq!(db.take_face_requests(1).iter().map(|s| s.style.as_str()).collect::<Vec<_>>(), ["Bold"]);
    assert_eq!(state(&db, "Room Fam 001", "Regular"), Some(State::Queued));
    assert_eq!(take(&db).iter().map(|s| s.style.as_str()).collect::<Vec<_>>(), ["Regular"]);
}

/// A fetched face must be what the index says (RFC-0034 section 3): bytes of another family, or
/// another weight, are refused as a mismatch and add nothing, as a failed fetch is refused with the
/// host's reason; the right file loads, and type draws in it.
#[test]
fn a_fetched_face_must_be_what_the_index_says() {
    let db = db();
    let other = face("Other Fam 001", "Regular", 400);
    let bold = face("Right Fam 001", "Bold", 700);
    let regular = face("Right Fam 001", "Regular", 400);
    let set = index(&[(
        "Right Fam 001",
        &[
            File { path: "r/Regular.ttf", bytes: &regular, weight: 400 },
            File { path: "r/Light.ttf", bytes: &bold, weight: 300 },
            File { path: "r/Medium.ttf", bytes: &other, weight: 500 },
        ],
    )]);
    db.set_host_indexes(vec![("page".into(), set.clone())]).unwrap();
    for (style, fetched) in [("Medium", Ok(other.clone())), ("Light", Ok(bold.clone())), ("Regular", Err("HTTP 503".to_string()))] {
        draw(&db, "Right Fam 001", style);
        let req = take(&db).remove(0);
        let settled = db.settle(&req, fetched.clone());
        assert!(
            matches!((&settled, &fetched), (Settled::Refused(Refusal::Mismatch(_)), Ok(_)) | (Settled::Refused(Refusal::Fetch(_)), Err(_))),
            "{style}"
        );
        assert!(!db.has_family("Other Fam 001") && !db.has_family("Right Fam 001"), "{style}: nothing added");
        assert_eq!(state(&db, "Right Fam 001", style), Some(State::Failed), "{style}");
        draw(&db, "Right Fam 001", style);
        assert!(take(&db).is_empty(), "{style}: not asked for again by itself");
    }
    db.set_host_indexes(vec![("page".into(), set)]).unwrap();
    draw(&db, "Right Fam 001", "Regular");
    let req = take(&db).remove(0);
    let generation = db.generation();
    assert!(matches!(db.settle(&req, Ok(regular)), Settled::Added(n) if n > 0));
    assert_ne!(db.generation(), generation, "the fonts changed");
    assert!(db.has_family("Right Fam 001") && db.family_list().iter().any(|f| f == "Right Fam 001"), "available");
    assert_eq!(state(&db, "Right Fam 001", "Regular"), Some(State::Loaded));
    assert_eq!(draw(&db, "Right Fam 001", "Regular").map(|f| f.family.clone()).as_deref(), Some("Right Fam 001"), "drawn in it");
    assert!(take(&db).is_empty(), "and asked for no more");
    assert_eq!(db.settle(&req, Ok(face("Right Fam 001", "Regular", 400))), Settled::Stale, "added already");
}

/// A face that failed is asked for again once the host gives its indexes again, the same set
/// included: a source the host adds again replaces the failed one (RFC-0034 section 5.3).
#[test]
fn a_failed_face_is_asked_for_again_once_its_index_is_added_again() {
    let db = db();
    let (index, ..) = two_styles("Failed Fam 01");
    db.set_host_indexes(vec![("page".into(), index.clone())]).unwrap();
    draw(&db, "Failed Fam 01", "Regular");
    let req = take(&db).remove(0);
    assert!(matches!(db.settle(&req, Err("HTTP 503".into())), Settled::Refused(_)));
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    assert_eq!(state(&db, "Failed Fam 01", "Regular"), None, "forgotten");
    draw(&db, "Failed Fam 01", "Regular");
    assert_eq!(take(&db).iter().map(FaceRequest::key).collect::<Vec<_>>(), [req.key()], "asked for again");
}

/// A new set asks again for a face being fetched, so a fetch the host lost isn't waited on for
/// the session. Whichever fetch arrives first is added, and the face isn't taken again; the old
/// fetch's failure is stale, and so is its arrival once the face is added.
#[test]
fn a_face_being_fetched_is_asked_for_again_by_a_new_set() {
    let db = db();
    let (index, regular, _) = two_styles("Flight Fam 0A");
    db.set_host_indexes(vec![("page".into(), index.clone())]).unwrap();
    draw(&db, "Flight Fam 0A", "Regular");
    let old = take(&db).remove(0);
    db.set_host_indexes(vec![("page".into(), index.clone())]).unwrap();
    draw(&db, "Flight Fam 0A", "Regular");
    assert_eq!(db.settle(&old, Err("HTTP 503".into())), Settled::Stale, "not the fetch type waits on");
    assert_eq!(db.settle(&old, Ok(b"truncated".to_vec())), Settled::Stale, "nor its bad bytes");
    let new = take(&db).remove(0);
    assert_eq!(db.settle(&old, Err("HTTP 503".into())), Settled::Stale, "nor once the face is taken again");
    assert_eq!(state(&db, "Flight Fam 0A", "Regular"), Some(State::Fetching(new.take)));
    assert!(matches!(db.settle(&old, Ok(regular.clone())), Settled::Added(_)), "its good bytes are added");
    assert_eq!(db.settle(&new, Err("HTTP 503".into())), Settled::Stale, "and the new fetch is done with");
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    draw(&db, "Flight Fam 0A", "Bold");
    let _ = take(&db);
    assert_eq!(db.settle(&old, Ok(regular)), Settled::Stale, "added already, also after a new set");
}

/// An index may list the same bytes under two paths, each claiming its own style: the request is
/// the entry the style found.
#[test]
fn the_same_bytes_under_two_paths_are_two_faces() {
    let db = db();
    let bold = face("Twin Fam 0001", "Bold", 700);
    let index = index(&[(
        "Twin Fam 0001",
        &[File { path: "t/Regular.ttf", bytes: &bold, weight: 400 }, File { path: "t/Bold.ttf", bytes: &bold, weight: 700 }],
    )]);
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    draw(&db, "Twin Fam 0001", "Bold");
    let req = take(&db).remove(0);
    assert_eq!((req.file.path.as_str(), req.file.weight), ("t/Bold.ttf", 700));
    assert!(matches!(db.settle(&req, Ok(bold)), Settled::Added(_)));
}

/// Type set in a family before the host lists it asks for nothing then, and for its face once it
/// is laid out again after the set arrives.
#[test]
fn type_set_before_the_index_arrives_asks_once_laid_out_again() {
    let db = db();
    let (index, ..) = two_styles("Early Fam 01");
    draw(&db, "Early Fam 01", "Regular");
    assert!(take(&db).is_empty(), "no index yet");
    let generation = db.generation();
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    assert_ne!(db.generation(), generation, "type is laid out again");
    draw(&db, "Early Fam 01", "Regular");
    assert_eq!(take(&db).len(), 1, "and asks for its face");
}

/// A face no index lists any longer when it arrives is stale: neither added nor failed.
#[test]
fn a_late_face_of_a_replaced_index_is_dropped() {
    let db = db();
    let (first, regular, _) = two_styles("Late Face 001");
    db.set_host_indexes(vec![("page".into(), first.clone())]).unwrap();
    draw(&db, "Late Face 001", "Regular");
    let req = take(&db).remove(0);
    let other = face("Late Face 001", "Regular", 401);
    let replaced = index(&[("Late Face 001", &[File { path: "f/Regular.ttf", bytes: &other, weight: 401 }])]);
    db.set_host_indexes(vec![("page".into(), replaced)]).unwrap();
    assert_eq!(db.settle(&req, Ok(regular)), Settled::Stale);
    assert!(!db.has_family("Late Face 001"), "nothing added");
    assert_eq!(db.settle(&req, Err("HTTP 404".into())), Settled::Stale, "a failed fetch of it too");
    assert_eq!(state(&db, "Late Face 001", "Regular"), None, "and nothing failed");
    db.set_host_indexes(vec![("page".into(), first)]).unwrap();
    draw(&db, "Late Face 001", "Regular");
    assert_eq!(state(&db, "Late Face 001", "Regular"), Some(State::Queued), "listed again: asked for again");
    assert_eq!(db.settle(&req, Err("HTTP 404".into())), Settled::Stale, "the old fetch's failure isn't the new one's");
    assert_eq!(take(&db).len(), 1);
}

/// Each set replaces the one before (section 1.3): an index left out is gone, with what was asked
/// of it, and a face queued is taken as the new set lists it. The first index that lists a family
/// owns it, and the family is listed once.
#[test]
fn a_set_of_indexes_replaces_the_one_before() {
    let db = db();
    let ((one, one_regular, _), (two, ..)) = (two_styles("Set One Fam01"), two_styles("Set Two Fam01"));
    let again = index(&[("Set One Fam01", &[File { path: "o/Bold.ttf", bytes: b"other", weight: 700 }])]);
    assert_eq!(
        db.set_host_indexes(vec![("page".into(), one), ("page-2".into(), two), ("page-3".into(), again)]).ok(),
        Some(vec!["Set One Fam01".to_string(), "Set Two Fam01".to_string()])
    );
    draw(&db, "Set One Fam01", "Bold");
    assert_eq!(take(&db).iter().map(|s| s.urls[0].as_str()).collect::<Vec<_>>(), ["https://fonts.test/f/Bold.ttf"], "the first index's");
    draw(&db, "Set One Fam01", "Regular");
    draw(&db, "Set Two Fam01", "Regular");
    let moved = index(&[("Set One Fam01", &[File { path: "moved/Regular.ttf", bytes: &one_regular, weight: 400 }])]);
    assert_eq!(db.set_host_indexes(vec![("page".into(), moved)]).ok(), Some(vec!["Set One Fam01".to_string()]));
    assert_eq!(&*db.host_families(), ["Set One Fam01"], "left out: gone");
    draw(&db, "Set One Fam01", "Regular");
    assert_eq!(take(&db).iter().map(|s| s.urls[0].as_str()).collect::<Vec<_>>(), ["https://fonts.test/moved/Regular.ttf"]);
    assert_eq!(db.set_host_indexes(vec![]).ok(), Some(vec![]), "an empty set takes every index away");
    assert!(db.host_families().is_empty());
}

/// A set is taken whole or not at all.
#[test]
fn a_bad_set_changes_nothing() {
    let db = db();
    let ((good, ..), (before, ..)) = (two_styles("Whole Fam 001"), two_styles("Before Fam 01"));
    db.set_host_indexes(vec![("page".into(), before)]).unwrap();
    draw(&db, "Before Fam 01", "Regular");
    let generation = db.generation();
    let bad = String::from_utf8(two_styles("Whole Fam 002").0).unwrap().replace("https://", "http://").into_bytes();
    assert!(matches!(db.set_host_indexes(vec![("a".into(), good.clone()), ("b".into(), bad)]), Err(HostIndexError::Index { .. })));
    assert!(matches!(db.set_host_indexes(vec![("a".into(), good.clone()), ("a".into(), good)]), Err(HostIndexError::Duplicate { .. })));
    assert_eq!(&*db.host_families(), ["Before Fam 01"], "the set before stays");
    assert_eq!(db.generation(), generation, "type isn't laid out again");
    assert_eq!(take(&db).len(), 1, "and what type asked of it stays asked");
}

/// Two families whose names differ only by spaces or punctuation are one, the first listed, as a
/// fetched face's check can't tell them apart: Google Fonts' own index lists two such.
#[test]
fn indistinct_family_names_are_one_family() {
    let db = db();
    let (a, b) = (face("Foo Bar", "Regular", 400), face("FooBar", "Regular", 400));
    let index =
        index(&[("Foo Bar", &[File { path: "a/R.ttf", bytes: &a, weight: 400 }]), ("FooBar", &[File { path: "b/R.ttf", bytes: &b, weight: 400 }])]);
    assert_eq!(db.set_host_indexes(vec![("page".into(), index)]).ok(), Some(vec!["Foo Bar".to_string()]));
    draw(&db, "FooBar", "Regular");
    assert_eq!(take(&db).iter().map(|r| r.urls[0].as_str()).collect::<Vec<_>>(), ["https://fonts.test/a/R.ttf"]);
}

/// A document's composite font of a host family's name is the document's own: type set in it asks
/// the host for nothing (RFC-0034 section 6).
#[test]
fn a_composite_font_of_a_host_family_s_name_asks_for_nothing() {
    let db = db();
    let (shadow, ..) = two_styles("Comp Fam 0001");
    db.set_host_indexes(vec![("page".into(), shadow)]).unwrap();
    assert!(db.set_composite_font(&vectorcraft_doc::CompositeFont::new("Comp Fam 0001", "Source Sans 3", "Regular")));
    draw(&db, "Comp Fam 0001", "Regular");
    assert!(take(&db).is_empty());
}

/// A face whose bytes arrived while an installed file drew it is asked for again once the file is
/// removed and the fonts rescanned: the face the database drew in went with the file.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_face_an_installed_file_drew_is_asked_for_again_once_the_file_goes() {
    let dir = std::env::temp_dir().join(format!("vc-host-fonts-{}-installed", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let (index, regular, _) = two_styles("Disk Fam 0001");
    db.set_host_indexes(vec![("page".into(), index)]).unwrap();
    draw(&db, "Disk Fam 0001", "Regular");
    let req = take(&db).remove(0);
    let path = dir.join("Regular.ttf");
    std::fs::write(&path, &regular).unwrap();
    db.load_system_fonts();
    assert!(draw(&db, "Disk Fam 0001", "Regular").is_some_and(|f| f.family == "Disk Fam 0001"), "the installed file draws it");
    assert_eq!(db.settle(&req, Ok(regular)), Settled::Added(0), "nothing of its own");
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&dir).unwrap();
    db.load_system_fonts();
    draw(&db, "Disk Fam 0001", "Regular");
    assert_eq!(take(&db).len(), 1, "asked for again");
}
