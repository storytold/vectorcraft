use super::*;
use crate::{FileFontInfo, FileGlyph, build_file_font, layout};
use kurbo::{Point, Rect, Shape};
use vectorcraft_doc::{CharStyle, Document, FILE_FONT_MIME, FileFont, FileFonts, ImageBlob, Node, NodeId, NodeKind, TextObject};

const FAMILY: &str = "Owned File Font Regression";

fn blob(width: f64) -> ImageBlob {
    family_blob(FAMILY, width)
}

fn family_blob(family: &str, width: f64) -> ImageBlob {
    let glyph = FileGlyph { ch: 'x', outline: Rect::new(0.0, 0.0, width, 700.0).to_path(0.1), advance: width + 100.0 };
    let info = FileFontInfo { family: family.into(), style: "Regular".into(), ..Default::default() };
    ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &[glyph]).unwrap())
}

/// Inserted text keeps its retained face until the requested font changes.
#[test]
fn insertion_in_another_font_releases_the_retained_face() {
    let db = FontDb::global();
    let family = "Retained Insertion Fixture";
    let blob = family_blob(family, 600.0);
    let retained = db.keep_file_font(&blob).expect("the file font");
    let style = CharStyle { font_family: family.into(), file_font_id: Some(retained.id()), ..Default::default() };
    let same = crate::edit::with_insert_font(style.clone(), family.into(), "Regular".into());
    assert_eq!(db.style_face(&same).unwrap().id(), retained.id());
    let inserted = crate::edit::with_insert_font(style, crate::FALLBACK_FAMILY.into(), "Regular".into());
    assert_eq!(inserted.file_font_id, None);
    assert_eq!(db.style_face(&inserted).unwrap().family, crate::FALLBACK_FAMILY);
}

fn text(key: &str) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, "x", CharStyle { font_family: FAMILY.into(), size: 20.0, ..Default::default() });
    t.file_fonts = Some(Box::new(FileFonts::new(vec![FileFont { family: FAMILY.into(), style: "Regular".into(), key: key.into() }], "x")));
    t
}

fn document(key: &str, blob: ImageBlob) -> Document {
    let mut doc = Document::new(100.0, 100.0);
    doc.images.insert(key.into(), blob);
    doc.layers.push(Arc::new(Node::new(NodeId(100), NodeKind::Text(Box::new(text(key))))));
    doc
}

fn first_text(doc: &Document) -> &TextObject {
    let NodeKind::Text(t) = &doc.layers.last().unwrap().kind else { panic!("text") };
    t
}

#[cfg(target_os = "linux")]
#[test]
fn a_carried_font_takes_precedence_over_a_metric_substitute() {
    let db = FontDb::with_font_dirs(vec![]);
    let substitute = family_blob("Liberation Sans", 900.0);
    assert_eq!(db.add_font(substitute.bytes.to_vec()), 1);
    let mut t = TextObject::point(Point::ZERO, "x", CharStyle { font_family: "Arial".into(), ..Default::default() });
    let substitution = layout(&db, &t).glyphs[0].font_id;
    assert_eq!(db.face_by_id(substitution).unwrap().family, "Liberation Sans");

    let owned = family_blob("Arial", 300.0);
    t.file_fonts = Some(Box::new(FileFonts::new(vec![FileFont { family: "Arial".into(), style: "Regular".into(), key: "carried".into() }], "x")));
    assert!(db.bind_file_fonts(&mut t, |_| Some(&owned)));
    let carried = layout(&db, &t).glyphs[0].font_id;
    assert_ne!(carried, substitution);
    assert_eq!(db.face_by_id(carried).unwrap().file_data(), owned.bytes.as_slice());
    assert_eq!(t.runs[0].style.font_family, "Arial");
}

#[test]
fn chosen_keys_cannot_replace_another_documents_owned_font() {
    for reverse in [false, true] {
        let db = FontDb::with_font_dirs(vec![]);
        let (a, b) = (blob(200.0), blob(800.0));
        // A chooses the exact key an honest B derives from its different bytes.
        let key = b.content_key();
        let (mut da, mut dbb) = (document(&key, a.clone()), document(&key, b.clone()));
        let (first, second) = if reverse { (&mut dbb, &mut da) } else { (&mut da, &mut dbb) };
        assert!(db.bind_document_file_fonts(first).is_empty());
        assert!(db.bind_document_file_fonts(second).is_empty());
        for (doc, owned) in [(&da, &a), (&dbb, &b)] {
            let laid = layout(&db, first_text(doc));
            assert_eq!(laid.glyphs.len(), 1);
            let face = db.face_by_id(laid.glyphs[0].font_id).unwrap();
            assert_eq!(face.file_data(), owned.bytes.as_slice());
        }
        assert!(layout(&db, first_text(&dbb)).bounds.width() > layout(&db, first_text(&da)).bounds.width() * 2.0);
    }
}

#[test]
fn metadata_and_forged_internal_family_do_not_authorize_global_faces() {
    let db = FontDb::with_font_dirs(vec![]);
    let owned = blob(500.0);
    let face = db.keep_file_font(&owned).unwrap();
    let id = face.id();
    let mut missing = text(&owned.content_key());
    assert!(!db.bind_file_fonts(&mut missing, |_| None));
    assert!(db.file_faces(&missing).is_empty());
    assert!(layout(&db, &missing).glyphs.iter().all(|g| g.font_id != id));

    let mut json = serde_json::to_value(CharStyle::default()).unwrap();
    json["font_family"] = format!("\u{1}file font {id}").into();
    json["file_font_id"] = id.into();
    let forged: CharStyle = serde_json::from_value(json).unwrap();
    assert_eq!(forged.file_font_id, None);
    assert!(db.style_face(&forged).is_none_or(|face| face.id() != id));
    let forged = TextObject::point(Point::ZERO, "x", forged);
    assert!(layout(&db, &forged).glyphs.iter().all(|g| g.font_id != id));

    let mut owned_text = text("chosen");
    assert!(db.bind_file_fonts(&mut owned_text, |_| Some(&owned)));
    let serialized = serde_json::to_string(&owned_text).unwrap();
    let unowned: TextObject = serde_json::from_str(&serialized).unwrap();
    assert!(db.file_faces(&unowned).is_empty(), "runtime authorization never travels as metadata");
    let mut invalid = document("chosen", ImageBlob::new(FILE_FONT_MIME, b"not a font".to_vec()));
    let warnings = db.bind_document_file_fonts(&mut invalid);
    assert!(warnings.iter().any(|w| w.contains(FAMILY) && w.contains("substitute")));
    assert!(db.file_faces(first_text(&invalid)).is_empty());
}

/// Text gets its font below 40 levels of opacity masks that two objects share at each level, and the objects go on
/// sharing the masks. Art without such text stays the same art.
#[test]
fn text_in_deeply_shared_opacity_masks_gets_its_font() {
    const LEVELS: u64 = 40;
    let db = FontDb::with_font_dirs(vec![]);
    let deep = |mut art: Node| {
        for id in (0..LEVELS).map(|level| 200 + 3 * level) {
            let mask = vectorcraft_doc::OpacityMask::new(art, true);
            let owners = [id + 1, id + 2].map(|id| Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone())))));
            art = Node::group(NodeId(id), owners.into());
        }
        Arc::new(art)
    };
    let mut doc = document("carried", blob(500.0));
    let text = doc.layers.pop().unwrap();
    doc.layers.push(deep(Node::group(NodeId(101), vec![])));
    let plain = doc.layers.last().unwrap().clone();
    doc.layers.push(deep((*text).clone()));
    assert_eq!(db.bind_document_file_fonts(&mut doc), Vec::<String>::new());

    assert!(Arc::ptr_eq(&doc.layers[doc.layers.len() - 2], &plain));
    let mut art = doc.layers.last().unwrap();
    for level in 0..LEVELS {
        let [first, second] = [0, 1].map(|i| &art.children().unwrap()[i].extras().mask.as_ref().unwrap().art);
        assert!(Arc::ptr_eq(first, second), "level {level}");
        art = first;
    }
    let NodeKind::Text(bound) = &art.kind else { panic!("the text at the bottom") };
    let face = db.file_faces(bound)[0].clone().unwrap();
    assert_eq!(face.file_data(), doc.images["carried"].bytes.as_slice());
}

#[test]
fn only_fonts_referenced_by_active_runs_consume_allowance() {
    let db = FontDb::with_font_dirs(vec![]);
    let mut doc = Document::new(100.0, 100.0);
    for i in 0..32 {
        doc.images.insert(format!("unused-{i}"), blob(100.0 + f64::from(i)));
    }
    let mut unused_reference = text("unused-0");
    unused_reference.runs[0].style.font_family = "Another Missing Family".into();
    doc.layers.push(Arc::new(Node::new(NodeId(100), NodeKind::Text(Box::new(unused_reference)))));
    assert!(db.bind_document_file_fonts(&mut doc).is_empty());
    assert!(db.read_file_faces().by_id.is_empty());
    let wanted = blob(900.0);
    let face = db.keep_file_font_up_to(&wanted, 1).unwrap();
    assert_eq!(face.file_data(), wanted.bytes.as_slice());
    assert_eq!(db.read_file_faces().by_id.len(), 1);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_document_folder_face_does_not_override_an_embedded_face() {
    let family = "Embedded Folder Precedence Fixture";
    let db = FontDb::with_font_dirs(vec![]);
    let dir = std::env::temp_dir().join(format!("vc-file-font-{}-document-precedence", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Folder.ttf");
    std::fs::write(&path, family_blob(family, 800.0).bytes.as_slice()).unwrap();
    assert!(db.use_document_fonts(1, db.read_unloaded_file(&path, u64::MAX).faces));
    std::fs::remove_dir_all(&dir).unwrap();
    let (folder, matched) = db.resolve(family, "Regular").unwrap();
    assert_eq!(matched, FontMatch::Exact);
    assert!(db.is_document_face(folder.id()));

    let mut t = TextObject::point(Point::ZERO, "x", CharStyle { font_family: family.into(), ..Default::default() });
    t.file_fonts = Some(Box::new(FileFonts::new(vec![FileFont { family: family.into(), style: "Regular".into(), key: "carried".into() }], "x")));
    let mut doc = Document::new(100.0, 100.0);
    doc.images.insert("carried".into(), family_blob(family, 200.0));
    doc.layers.push(Arc::new(Node::new(NodeId(100), NodeKind::Text(Box::new(t)))));
    assert!(db.bind_document_file_fonts(&mut doc).is_empty());

    let drawn = layout(&db, first_text(&doc)).glyphs[0].font_id;
    assert!(db.is_file_font(drawn));
    assert_eq!(db.unavailable_fonts(&doc).carried, [family]);

    let mut missing = doc.clone();
    missing.images.clear();
    let warnings = db.bind_document_file_fonts(&mut missing);
    assert!(warnings.iter().any(|w| w.contains(family) && w.contains("substitute")));

    assert_eq!(db.add_font(family_blob(family, 500.0).bytes.to_vec()), 1);
    assert!(db.bind_document_file_fonts(&mut missing).is_empty());
    let drawn = layout(&db, first_text(&doc)).glyphs[0].font_id;
    assert_eq!(drawn, db.resolve(family, "Regular").unwrap().0.id());
    assert_ne!(drawn, folder.id());
    assert!(db.unavailable_fonts(&doc).carried.is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn removing_an_installed_exact_face_uses_the_owned_snapshot_fallback() {
    let dir = std::env::temp_dir().join(format!("vc-file-font-{}-installed-fallback", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let installed_path = dir.join("Installed.ttf");
    std::fs::write(&installed_path, blob(800.0).bytes.as_slice()).unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    db.set_system_fallback(false);
    let installed_id = {
        let (face, matched) = db.resolve(FAMILY, "Regular").unwrap();
        assert_eq!(matched, super::super::traits::FontMatch::Exact);
        face.id()
    };
    let mut doc = document("carried", blob(200.0));
    assert!(db.bind_document_file_fonts(&mut doc).is_empty());
    assert!(db.file_faces(first_text(&doc)).is_empty(), "the installed exact face still wins");
    assert_eq!(layout(&db, first_text(&doc)).glyphs[0].font_id, installed_id);
    assert_eq!(db.read_file_faces().by_id.len(), 1, "the referenced carried resource is admitted while dormant");
    let (carried_id, weak) = {
        let face = first_text(&doc).file_fonts.as_ref().unwrap().face("carried").unwrap();
        assert_ne!(face.id(), installed_id);
        assert_eq!(face.bytes(), doc.images["carried"].bytes.as_slice());
        (face.id(), Arc::downgrade(&face))
    };
    let undo = doc.clone();
    let resource = doc.images["carried"].clone();
    let cached_text = first_text(&doc).clone();
    let replacement = blob(900.0);
    assert!(db.keep_file_font_up_to(&replacement, 1).is_none(), "dormant owned resources count toward the live allowance");

    std::fs::remove_file(&installed_path).unwrap();
    std::fs::remove_dir(&dir).unwrap();
    assert_eq!(db.load_system_fonts(), 0);
    assert!(db.face_by_id(installed_id).is_none());
    for retained in [&doc, &undo] {
        assert_eq!(layout(&db, first_text(retained)).glyphs[0].font_id, carried_id, "removal needs no reopen or rebind");
    }

    doc.images.clear();
    assert!(!db.bind_document_file_fonts(&mut doc).is_empty());
    assert!(db.file_faces(first_text(&doc)).is_empty());
    drop(doc);
    assert_eq!(layout(&db, first_text(&undo)).glyphs[0].font_id, carried_id, "current-document rebinding cannot revoke Undo ownership");
    drop(undo);
    assert_eq!(layout(&db, &cached_text).glyphs[0].font_id, carried_id, "a resource snapshot still owns the carried face");
    assert!(db.keep_file_font_up_to(&replacement, 1).is_none());
    drop(resource);
    assert!(weak.upgrade().is_none());
    assert!(db.face_by_id(carried_id).is_none());
    assert!(db.file_faces(&cached_text).is_empty(), "text bindings alone do not own admission");
    assert!(db.keep_file_font_up_to(&replacement, 1).is_some(), "closing the last resource owner releases allowance");
}

/// Each live file font takes one place, which it gives back when its owner drops it.
#[test]
fn room_for_file_fonts_counts_the_live_ones() {
    let db = FontDb::with_font_dirs(vec![]);
    let all = super::super::MAX_FILE_FACES;
    assert!(db.has_room_for_file_fonts(all));
    assert!(!db.has_room_for_file_fonts(all + 1));
    let owner = blob(200.0);
    let face = db.keep_file_font_up_to(&owner, 1).unwrap();
    assert!(db.has_room_for_file_fonts(all - 1));
    assert!(!db.has_room_for_file_fonts(all));
    drop((face, owner));
    assert!(db.has_room_for_file_fonts(all));
}

#[test]
fn document_snapshots_and_inflight_faces_keep_only_live_allowance() {
    let db = FontDb::with_font_dirs(vec![]);
    let (a, b) = (blob(200.0), blob(800.0));
    let mut doc = document("k", a.clone());
    assert!(db.bind_document_file_fonts(&mut doc).is_empty());
    let original = layout(&db, first_text(&doc));
    let id = original.glyphs[0].font_id;
    let inflight = db.face_by_id(id).unwrap();
    let weak = Arc::downgrade(&inflight);
    let open_document = Arc::new(doc);
    let undo_or_copy = open_document.clone();
    let resource_copy = (*open_document).clone();
    let cached_node = open_document.layers.last().unwrap().clone();
    let cached_text = first_text(&open_document).clone();
    let before_expiry = cached_text.clone();
    assert!(db.keep_file_font_up_to(&b, 1).is_none());
    // Identical content may share a live face even while the allowance is full.
    assert_eq!(db.keep_file_font_up_to(&a, 1).unwrap().id(), id);
    drop(open_document);
    assert_eq!(layout(&db, first_text(&undo_or_copy)).glyphs[0].font_id, id);
    assert!(db.keep_file_font_up_to(&b, 1).is_none());
    drop(undo_or_copy);
    assert!(db.keep_file_font_up_to(&b, 1).is_none(), "a copied document owns its image resources too");
    drop(resource_copy);
    drop(a);
    assert!(db.keep_file_font_up_to(&b, 1).is_none(), "an in-flight font Arc still owns its slot");
    drop(inflight);
    assert!(weak.upgrade().is_none());
    assert!(db.face_by_id(id).is_none());
    assert_eq!(cached_text, before_expiry, "weak expiry must not change cache identity");
    assert!(db.file_faces(&cached_text).is_empty());
    let NodeKind::Text(cached) = &cached_node.kind else { panic!("text") };
    assert!(db.file_faces(cached).is_empty(), "a cached node is not a resource owner");
    let recovered = db.keep_file_font_up_to(&b, 1).unwrap();
    assert_eq!(recovered.file_data(), b.bytes.as_slice());
    assert_eq!(db.read_file_faces().by_id.len(), 1, "dead slots were reaped, not accumulated");
    assert_eq!(db.read_file_faces().by_key.len(), 1);
    assert_eq!(db.read_file_faces().by_blob.len(), 1);
}

#[test]
fn cloned_and_mutated_blobs_cannot_reuse_an_old_runtime_face() {
    let db = FontDb::with_font_dirs(vec![]);
    let (a, b) = (blob(200.0), blob(800.0));
    let first = db.keep_file_font(&a).unwrap();
    let mut changed = a.clone();
    assert_eq!(changed, a, "runtime ownership does not change blob equality");
    changed.bytes = b.bytes.clone();
    // Cloning must not propagate a stale lease after public bytes were replaced.
    let copied = changed.clone();
    assert!(copied.file_font.lock().unwrap().is_none());
    assert!(changed.file_font.lock().unwrap().is_none());
    let second = db.keep_file_font(&copied).unwrap();
    assert_ne!(first.id(), second.id());
    assert_eq!(second.file_data(), b.bytes.as_slice());
    assert_eq!(first.file_data(), a.bytes.as_slice());
    let mut invalid = copied.clone();
    invalid.bytes = Arc::new(b"invalid replacement".to_vec());
    assert!(db.keep_file_font(&invalid).is_none());
    assert!(invalid.file_font.lock().unwrap().is_none());
}

#[test]
fn file_font_height_references_measure_the_owned_face() {
    use vectorcraft_doc::FontHeightReference;
    let db = FontDb::with_font_dirs(vec![]);
    let owned = ImageBlob::new(FILE_FONT_MIME, crate::test_fonts::height_font(true).expect("the fixture has explicit OS/2 heights"));
    let mut t = text("k");
    assert!(db.bind_file_fonts(&mut t, |_| Some(&owned)));
    let face = db.file_faces(&t)[0].clone().unwrap();
    let height = face.font_height(FontHeightReference::CapHeight, false).unwrap();
    t.runs[0].style.font_height_reference = FontHeightReference::CapHeight;
    let mut em = t.clone();
    em.runs[0].style.font_height_reference = FontHeightReference::EmBox;
    em.runs[0].style.size /= height;
    assert!((layout(&db, &t).bounds.width() - layout(&db, &em).bounds.width()).abs() < 1e-6);
    assert_eq!(t.runs[0].style.file_font_id, None, "internal layout ids never enter source runs");
}

/// A TrueType font named as one whose instructions move strokes into place. Glyph 1 is a square of 100 units, and glyph
/// 2 is two of them in one place, the second of which the glyph's program moves right by 300 units.
fn instructed_font() -> Vec<u8> {
    let words = |values: &[u16]| values.iter().flat_map(|value| value.to_be_bytes()).collect::<Vec<u8>>();
    // The outline's four points on the curve, each a two-byte step from the one before.
    let square = [words(&[1, 0, 0, 100, 100, 3, 0]), vec![1; 4], words(&[0, 100, 0, 100u16.wrapping_neg(), 0, 0, 100, 0])].concat();
    let [high, low] = (300i16 * 64).to_be_bytes();
    // SVTCA[x], PUSHB[0] 4, SLOOP, PUSHB[3] 4 5 6 7, PUSHW[0] 300 pixels in 1/64 pixel, SHPIX.
    let program = [0x01, 0xB0, 4, 0x17, 0xB3, 4, 5, 6, 7, 0xB8, high, low, 0x38];
    // Two parts at the origin, then the length of the program.
    let moved = [words(&[1u16.wrapping_neg(), 0, 0, 100, 100, 0x0123, 1, 0, 0, 0x0103, 1, 0, 0, program.len() as u16]), program.to_vec()].concat();
    let (mut glyf, mut loca) = (Vec::new(), vec![0; 4]);
    for glyph in [vec![], square, moved] {
        glyf.extend(glyph);
        glyf.resize(glyf.len().next_multiple_of(4), 0);
        loca.extend((glyf.len() as u32).to_be_bytes());
    }
    let mut head = vec![0; 54];
    // 1,000 units an em, and long `loca` offsets.
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[51] = 1;
    let mut hhea = vec![0; 36];
    hhea[35] = 3;
    let mut maxp = vec![0; 32];
    (maxp[1], maxp[5]) = (1, 3);
    let name = crate::test_fonts::name_table(&[(1, "DFKai-SB"), (2, "Regular")]).unwrap();
    let mut font = write_fonts::FontBuilder::new();
    let tables =
        [(b"head", head), (b"hhea", hhea), (b"hmtx", words(&[500, 0]).repeat(3)), (b"maxp", maxp), (b"glyf", glyf), (b"loca", loca), (b"name", name)];
    for (tag, data) in tables {
        font.add_raw(write_fonts::types::Tag::new(tag), data);
    }
    font.build()
}

/// An installed font of this kind is drawn with its instructions; one a document carries is drawn from its stored
/// points, so a crafted document can't make its type take minutes to draw.
#[test]
fn a_font_a_document_carries_runs_no_instructions() {
    let bytes = instructed_font();
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(bytes.clone()), 1);
    let (installed, _) = db.resolve("DFKai-SB", "Regular").unwrap();
    let carried = db.keep_file_font(&ImageBlob::new(FILE_FONT_MIME, bytes)).unwrap();
    let width = |face: &FontFace| db.outline(face, 2).bounding_box().width();
    assert_eq!([width(&installed), width(&carried)], [400.0, 100.0]);
}

/// A font next to a document comes with it too, so its instructions do not run either.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_font_next_to_a_document_runs_no_instructions() {
    let dir = std::env::temp_dir().join(format!("vc-file-font-{}-document-instructions", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Instructed.ttf");
    std::fs::write(&path, instructed_font()).unwrap();
    let db = FontDb::with_font_dirs(vec![]);
    assert!(db.use_document_fonts(1, db.read_unloaded_file(&path, u64::MAX).faces));
    std::fs::remove_dir_all(&dir).unwrap();
    let (face, _) = db.resolve("DFKai-SB", "Regular").unwrap();
    assert!(db.is_document_face(face.id()));
    assert_eq!(db.outline(&face, 2).bounding_box().width(), 100.0);
}
