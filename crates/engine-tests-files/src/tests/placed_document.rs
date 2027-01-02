//! Placed documents: a VectorCraft document placed linked (`file.place`'s default for one read
//! from a file), drawn and output as vectors, saved with its preview, checked, updated and
//! relinked when the file changes, and turned into an editable copy (Break Link, Expand). A PDF
//! or `.ai` page places the same way.

use craft_geom::{Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeKind, PlacedDocument};

use crate::tests_links::{BLUE, Folder, RED, centre_colour, near, open, save, session, settle, write};
use crate::*;

include!("../../../engine/src/tests/support/placed_document.rs");

/// The active document gets a red symbol named `Star` of its own.
fn parent_star(s: &mut Session) {
    let star = Node::path(vectorcraft_doc::NodeId(901), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look(RED));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).symbols.push(vectorcraft_doc::Symbol {
        dynamic: false,
        name: "Star".into(),
        art: std::sync::Arc::new(star),
    });
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

/// Images and paths in `bytes`, a PDF, read back.
fn pdf_contents(bytes: &[u8]) -> (usize, usize) {
    // The page as drawn (not the VectorCraft document the PDF carries).
    let (doc, _) = crate::cmd::fileio::page_document(bytes, 0, &Default::default()).unwrap();
    let (mut images, mut paths) = (0, 0);
    doc.walk(|n| match n.kind {
        NodeKind::Image(_) => images += 1,
        NodeKind::Path { .. } | NodeKind::Compound { .. } => paths += 1,
        _ => {}
    });
    (images, paths)
}

#[test]
fn printing_recovers_shared_placed_art_from_an_excluded_layer() {
    let dir = Folder::new("print-shared-placed-art");
    let missing = dir.file("missing.vectorcraft");
    let alternate = dir.file("alternate.vectorcraft");
    let saved = dir.file("parent.vectorcraft");
    star_source(&missing, "print-shared-placed-art");
    let original = std::fs::read(&missing).unwrap();
    write(&alternate, &original);

    let mut s = session();
    let printed = place(&mut s, &missing);
    let hidden = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    let excluded = place(&mut s, &alternate);
    s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    save(&mut s, &saved);
    std::fs::remove_file(&missing).unwrap();
    std::fs::remove_file(&alternate).unwrap();
    open(&mut s, &saved);

    let key = placed(&s, printed).key;
    assert_eq!(key, placed(&s, excluded).key);
    assert!(s.doc().unwrap().doc.images[&key].is_proxy());

    // Older placements can lack a link hash while still sharing a content key.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).update_links_where(|l| l.path == alternate, |l| l.hash = None);

    // A changed copy cannot supply the missing link's original art.
    star_source(&alternate, "print-shared-placed-art-changed");
    let fallback = "placed document output as its preview";
    for format in ["pdf", "postscript"] {
        let reply = s.execute("file.print", &json!({"format": format})).unwrap();
        assert!(reply["warnings"].to_string().contains(fallback), "{format}: {}", reply["warnings"]);
    }

    write(&alternate, &original);
    for format in ["pdf", "postscript"] {
        let reply = s.execute("file.print", &json!({"format": format})).unwrap();
        assert!(!reply["warnings"].to_string().contains(fallback), "{format}: {}", reply["warnings"]);
        if format == "pdf" {
            let (images, paths) = pdf_contents(&decode(&reply));
            assert!(images == 0 && paths > 0, "expected vector art, got {images} images and {paths} paths");
        }
    }
    assert!(s.doc().unwrap().doc.images[&key].is_proxy(), "printing leaves the open document's preview intact");
}

#[test]
fn printing_recovers_relative_links_beside_the_alternate_placed_document() {
    use crate::tests_links::png;

    let original_dir = Folder::new("print-nested-original");
    let alternate_dir = Folder::new("print-nested-alternate");
    let original = original_dir.file("card.vectorcraft");
    let alternate = alternate_dir.file("card.vectorcraft");
    let original_image = original_dir.file("photo.png");
    let alternate_image = alternate_dir.file("photo.png");
    let pixels = png(600, 300, RED);
    write(&original_image, &pixels);
    let mut card = session();
    crate::tests_links::place(&mut card, &original_image);
    save(&mut card, &original);
    let alternate_bytes = std::fs::read(&original).unwrap();
    write(&alternate, &alternate_bytes);

    let mut s = session();
    let printed = place(&mut s, &original);
    let hidden = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    place(&mut s, &alternate);
    s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    let saved = original_dir.file("parent.vectorcraft");
    save(&mut s, &saved);
    std::fs::remove_file(&original).unwrap();
    std::fs::remove_file(&alternate).unwrap();
    std::fs::remove_file(&original_image).unwrap();
    open(&mut s, &saved);
    let placement = placed(&s, printed);
    assert!(s.doc().unwrap().doc.images[&placement.key].is_proxy());
    // Use the exact saved document bytes, including its relative link.
    write(&alternate, &alternate_bytes);
    // The original absolute path now has different pixels. Only the relative copy matches.
    write(&original_image, &png(600, 300, BLUE));
    for with_image in [true, false] {
        if with_image {
            write(&alternate_image, &pixels);
        } else {
            std::fs::remove_file(&alternate_image).unwrap();
        }
        let reply = s.execute("file.print", &json!({})).unwrap();
        let output = vectorcraft_pdf::import(&decode(&reply)).unwrap();
        let mut full_size = false;
        output.visit_images(|_, image| full_size |= image.width > vectorcraft_doc::links::PROXY_SIZE);
        assert_eq!(full_size, with_image, "warnings: {}", reply["warnings"]);
        assert_eq!(reply["warnings"].to_string().contains("linked image output as its preview"), !with_image);
        assert!(!reply["warnings"].to_string().contains("placed document output as its preview"));
        let postscript = s.execute("file.print", &json!({"format": "postscript"})).unwrap();
        assert_eq!(postscript["warnings"].to_string().contains("linked image output as its preview"), !with_image);
        let svg = s.execute("document.serialize", &json!({"format": "svg", "svg": {"images": "link"}})).unwrap();
        let xml = svg["text"].as_str().unwrap();
        let alternate = vectorcraft_svg::xml_escape(&alternate_image);
        let original = vectorcraft_svg::xml_escape(&original_image);
        assert_eq!(xml.contains(&format!("xlink:href=\"{alternate}\"")), with_image, "{xml}");
        assert_eq!(xml.contains(&format!("xlink:href=\"{original}\"")), !with_image, "{xml}");
        let warnings = svg["warnings"].to_string();
        assert_eq!(warnings.contains("changed or unverifiable linked image source"), !with_image, "{warnings}");
        assert!(!warnings.contains("linked image output as its preview"), "{warnings}");
    }
    assert_eq!(placed(&s, printed), placement);
}

#[test]
fn printing_recovers_a_nested_placed_document_from_a_verified_relative_copy() {
    let primary = Folder::new("print-nested-placement-primary");
    let backup = Folder::new("print-nested-placement-backup");
    let child = primary.file("child.vectorcraft");
    let child_copy = backup.file("child.vectorcraft");
    let card = primary.file("card.vectorcraft");
    let card_copy = backup.file("card.vectorcraft");
    let saved = primary.file("parent.vectorcraft");
    star_source(&child, "print-nested-relative-child");
    let child_bytes = std::fs::read(&child).unwrap();
    let mut s = session();
    place(&mut s, &child);
    save(&mut s, &card);
    let card_bytes = std::fs::read(&card).unwrap();
    write(&card_copy, &card_bytes);

    let mut s = session();
    let id = place(&mut s, &card_copy);
    save(&mut s, &saved);
    std::fs::remove_file(&card_copy).unwrap();
    std::fs::remove_file(&card).unwrap();
    open(&mut s, &saved);
    assert!(s.doc().unwrap().doc.images[&placed(&s, id).key].is_proxy());
    star_source(&child, "print-nested-relative-child-changed");
    write(&card_copy, &card_bytes);

    let print = |s: &mut Session| s.execute("file.print", &json!({})).unwrap();
    assert!(print(&mut s)["warnings"].to_string().contains("placed document output as its preview"));
    write(&child_copy, &child_bytes);
    let reply = print(&mut s);
    assert!(!reply["warnings"].to_string().contains("placed document output as its preview"));
    let (images, paths) = pdf_contents(&decode(&reply));
    assert!(images == 0 && paths > 0, "expected vector art, got {images} images and {paths} paths");
}

#[test]
fn printing_warns_for_a_missing_child_of_an_available_placement() {
    let dir = Folder::new("print-full-placement-missing-child");
    let child = dir.file("child.vectorcraft");
    let card = dir.file("card.vectorcraft");
    star_source(&child, "print-full-placement-child");
    let child_bytes = std::fs::read(&child).unwrap();
    let mut s = session();
    place(&mut s, &child);
    save(&mut s, &card);
    std::fs::remove_file(&child).unwrap();
    let mut s = session();
    let id = place(&mut s, &card);
    assert!(!s.doc().unwrap().doc.images[&placed(&s, id).key].is_proxy());

    let reply = s.execute("file.print", &json!({})).unwrap();
    let warning = "placed document output as its preview";
    assert!(reply["warnings"].to_string().contains(warning), "{}", reply["warnings"]);

    let mut cache = cmd::print::PreviewArtCache::default();
    let (preview, _) = cmd::print::preview_with_art(&s, &json!({}), &mut cache).unwrap();
    assert!(preview["warnings"].to_string().contains(warning), "{}", preview["warnings"]);
    write(&child, &child_bytes);
    assert!(cache.invalidate_changed_links(s.doc().ok()), "restoring the child invalidates the dialog preview");
    let (preview, _) = cmd::print::preview_with_art(&s, &json!({}), &mut cache).unwrap();
    assert!(!preview["warnings"].to_string().contains(warning), "{}", preview["warnings"]);
}

#[test]
fn print_recovers_a_preview_inside_two_held_placements() {
    let dir = Folder::new("print-two-held-placements");
    let photo = dir.file("photo.png");
    let inner = dir.file("inner.vectorcraft");
    let outer = dir.file("outer.vectorcraft");
    let pixels = crate::tests_links::png(600, 300, RED);
    write(&photo, &pixels);
    let mut source = session();
    crate::tests_links::place(&mut source, &photo);
    save(&mut source, &inner);

    let mut parent = session();
    place(&mut parent, &inner);
    let embedded = parent.execute("document.serialize", &json!({"format":"vectorcraft","includeLinked":true})).unwrap();
    write(&outer, &decode(&embedded));
    std::fs::remove_file(&photo).unwrap();
    std::fs::remove_file(&inner).unwrap();

    let mut job = session();
    let id = place(&mut job, &outer);
    assert!(!job.doc().unwrap().doc.images[&placed(&job, id).key].is_proxy());
    let warning = "linked image output as its preview";
    let preview = job.execute("print.preview", &json!({})).unwrap();
    assert!(preview["warnings"].to_string().contains(warning), "{preview}");
    write(&photo, &pixels);
    let (full_size, warnings) = print_image_resolution(&mut job);
    assert!(full_size, "the nested raster prints at full resolution: {warnings}");
    assert!(!warnings.contains(warning), "{warnings}");
}

#[test]
fn printing_recovers_raster_in_a_held_placement_without_a_cached_read() {
    use std::sync::Arc;

    let dir = Folder::new("print-cold-placed-read");
    let photo = dir.file("primary/photo.png");
    let card = dir.file("primary/card.vectorcraft");
    let copy = dir.file("backup/card.vectorcraft");
    let pixels = crate::tests_links::png(600, 300, RED);
    write(&photo, &pixels);
    let mut source = session();
    crate::tests_links::place(&mut source, &photo);
    save(&mut source, &card);
    write(&copy, &std::fs::read(&card).unwrap());
    std::fs::remove_file(&photo).unwrap();

    let mut job = session();
    let id = place(&mut job, &card);
    let hidden = job.execute("layer.new", &json!({"top": true})).unwrap()["id"].clone();
    job.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    let copy_id = place(&mut job, &copy);
    job.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    let placement = placed(&job, id);
    assert_eq!(placed(&job, copy_id).key, format!("{} 2", placement.key));

    let doc = Arc::make_mut(&mut job.doc_mut().unwrap().doc);
    let blob = doc.images.get_mut(&placement.key).unwrap();
    assert!(!blob.is_proxy(), "the outer placement must already hold its complete bytes");
    // A fresh load of the same bytes needn't share the allocation used to warm the canvas.
    blob.bytes = Arc::new(blob.bytes.as_ref().clone());
    assert!(vectorcraft_doc::placed_document::read_cached_file(&placement, &blob.bytes).is_none());

    // The normal canvas read searches from the primary card. Only output recovery tries the
    // verified outer copy's folder, where this unchanged raster is now available.
    write(&dir.file("backup/photo.png"), &pixels);
    let (full_size, warnings) = print_image_resolution(&mut job);
    assert!(full_size, "Print should recover the readable nested image: {warnings}");
    assert!(!warnings.contains("linked image output as its preview"), "{warnings}");
}

#[test]
fn print_checks_sibling_primary_placements_before_a_grandchild_searches_copies() {
    use std::sync::Arc;
    use vectorcraft_doc::placed_document::MAX_PLACED_READS;

    let dir = Folder::new("print-sibling-before-enclosing-copies");
    let grandchild = dir.file("live/grandchild.vectorcraft");
    let early = dir.file("live/early.vectorcraft");
    let late = dir.file("live/late.vectorcraft");
    let parent = dir.file("live/parent.vectorcraft");
    star_source(&grandchild, "missing grandchild");
    star_source(&late, "readable sibling");

    let mut nested = session();
    place(&mut nested, &grandchild);
    save(&mut nested, &early);
    let mut siblings = session();
    place(&mut siblings, &early);
    place(&mut siblings, &late);
    save(&mut siblings, &parent);
    std::fs::remove_file(&grandchild).unwrap();

    let mut job = session();
    let id = place(&mut job, &parent);
    let original = placed(&job, id);
    let hidden = job.execute("layer.new", &json!({"top":true})).unwrap()["id"].as_u64().unwrap();
    job.execute("layer.setProps", &json!({"id":hidden,"visible":false})).unwrap();
    let doc = Arc::make_mut(&mut job.doc_mut().unwrap().doc);
    for i in 0..=MAX_PLACED_READS {
        let mut copy = original.clone();
        copy.link = vectorcraft_doc::LinkInfo::new(dir.file(&format!("missing-{i}/parent.vectorcraft")));
        let id = doc.alloc_id();
        doc.insert(Some(NodeId(hidden)), i, Node::new(id, NodeKind::PlacedDocument(Box::new(copy)))).unwrap();
    }
    let printed = job.execute("file.print", &json!({})).unwrap();
    let warnings = printed["warnings"].to_string();
    assert!(warnings.contains("1 placed document output as its preview: the source search reached its read limit"), "{warnings}");
    let (_, paths) = pdf_contents(&decode(&printed));
    assert!(paths > 0, "the later sibling still prints as vectors");
}

#[test]
fn print_checks_a_child_document_before_searching_for_a_missing_raster_beside_copies() {
    use std::sync::Arc;

    use vectorcraft_doc::placed_document::MAX_PLACED_READS;

    let dir = Folder::new("print-primary-before-enclosing-copies");
    let child = dir.file("live/child.vectorcraft");
    let photo = dir.file("live/photo.png");
    let card = dir.file("live/card.vectorcraft");
    let saved = dir.file("parent.vectorcraft");
    star_source(&child, "print-primary-before-enclosing-copies-child");
    let pixels = crate::tests_links::png(600, 300, RED);
    write(&photo, &pixels);
    let mut source = session();
    place(&mut source, &child);
    crate::tests_links::place(&mut source, &photo);
    save(&mut source, &card);
    let card_bytes = std::fs::read(&card).unwrap();

    let mut job = session();
    let id = place(&mut job, &card);
    save(&mut job, &saved);
    std::fs::remove_file(&card).unwrap();
    std::fs::remove_file(&photo).unwrap();
    open(&mut job, &saved);

    let placement = placed(&job, id);
    assert!(job.doc().unwrap().doc.images[&placement.key].is_proxy());
    let hidden = job.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
    job.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    let doc = Arc::make_mut(&mut job.doc_mut().unwrap().doc);
    for i in 0..=MAX_PLACED_READS {
        let mut duplicate = placement.clone();
        duplicate.link = vectorcraft_doc::LinkInfo::new(dir.file(&format!("missing-copy-{i}/card.vectorcraft")));
        let id = doc.alloc_id();
        doc.insert(Some(NodeId(hidden)), i, Node::new(id, NodeKind::PlacedDocument(Box::new(duplicate)))).unwrap();
    }

    write(&card, &card_bytes);
    let warnings = job.execute("file.print", &json!({})).unwrap()["warnings"].to_string();
    // With the raster now available, only the placed child needs to search beside copies.
    write(&photo, &pixels);
    std::fs::remove_file(&child).unwrap();
    let exhausted = job.execute("file.print", &json!({})).unwrap()["warnings"].to_string();

    let ordered = warnings.contains("linked image output as its preview: the source search reached its read limit")
        && !warnings.contains("placed document output as its preview");
    let reported_limit = exhausted.contains("placed document output as its preview: the source search reached its read limit")
        && !exhausted.contains("placed document output as its preview: its file can't be found");
    assert_eq!((ordered, reported_limit), (true, true), "readable child: {warnings}; unchecked child: {exhausted}");
}

#[test]
fn print_recovers_a_readable_grandchild_before_an_unrelated_copy_search() {
    use std::sync::Arc;
    use vectorcraft_doc::placed_document::MAX_PLACED_READS;

    let dir = Folder::new("print-grandchild-before-enclosing-copies");
    let grandchild = dir.file("live/grandchild.vectorcraft");
    let readable = dir.file("live/readable.vectorcraft");
    let missing = dir.file("live/missing.vectorcraft");
    let parent = dir.file("live/parent.vectorcraft");
    star_source(&grandchild, "readable grandchild");
    star_source(&missing, "missing sibling");
    let mut nested = session();
    place(&mut nested, &grandchild);
    save(&mut nested, &readable);
    let mut siblings = session();
    place(&mut siblings, &readable);
    place(&mut siblings, &missing);
    save(&mut siblings, &parent);
    std::fs::remove_file(&missing).unwrap();

    let mut job = session();
    let id = place(&mut job, &parent);
    let original = placed(&job, id);
    let hidden = job.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
    job.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    let doc = Arc::make_mut(&mut job.doc_mut().unwrap().doc);
    for i in 0..=MAX_PLACED_READS {
        let mut copy = original.clone();
        copy.link = vectorcraft_doc::LinkInfo::new(dir.file(&format!("missing-{i}/parent.vectorcraft")));
        let id = doc.alloc_id();
        doc.insert(Some(NodeId(hidden)), i, Node::new(id, NodeKind::PlacedDocument(Box::new(copy)))).unwrap();
    }
    let printed = job.execute("file.print", &json!({})).unwrap();
    let warnings = printed["warnings"].to_string();
    let (_, paths) = pdf_contents(&decode(&printed));
    assert!(
        warnings.contains("1 placed document output as its preview: the source search reached its read limit") && paths > 0,
        "the missing sibling remains a preview but the readable grandchild prints as vectors: {warnings}"
    );
}

#[test]
fn printing_recovers_a_nested_image_beside_an_identical_outer_copy() {
    let dir = Folder::new("print-nested-copy-project");
    let photo = dir.file("original/primary/photo.png");
    let card = dir.file("original/primary/card.vectorcraft");
    let copy = dir.file("original/backup/card.vectorcraft");
    let saved = dir.file("original/parent.vectorcraft");
    let pixels = crate::tests_links::png(600, 300, RED);
    write(&photo, &pixels);
    let mut s = session();
    crate::tests_links::place(&mut s, &photo);
    save(&mut s, &card);
    let card_bytes = std::fs::read(&card).unwrap();
    write(&copy, &card_bytes);

    let mut s = session();
    let id = place(&mut s, &card);
    let hidden = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].clone();
    s.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    let duplicate = place(&mut s, &copy);
    s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    assert_eq!(placed(&s, duplicate).key, format!("{} 2", placed(&s, id).key));
    save(&mut s, &saved);
    for path in [&card, &copy, &photo] {
        std::fs::remove_file(path).unwrap();
    }
    std::fs::rename(dir.file("original"), dir.file("moved")).unwrap();
    open(&mut s, &dir.file("moved/parent.vectorcraft"));
    assert!(s.doc().unwrap().doc.images[&placed(&s, id).key].is_proxy());
    write(&dir.file("moved/primary/card.vectorcraft"), &card_bytes);
    write(&dir.file("moved/backup/card.vectorcraft"), &card_bytes);

    let (full_size, warnings) = print_image_resolution(&mut s);
    assert!(!full_size && warnings.contains("linked image output as its preview"), "{warnings}");
    write(&dir.file("moved/backup/photo.png"), &pixels);
    let (full_size, warnings) = print_image_resolution(&mut s);
    assert!(full_size && !warnings.contains("linked image output as its preview"), "{warnings}");
}

/// A placed file that is gone prints from an equal file in another folder, which has a key of its own.
#[test]
fn printing_reads_a_missing_placed_file_from_an_equal_one_in_another_folder() {
    let dir = Folder::new("print-equal-file-elsewhere");
    let card = dir.file("primary/card.vectorcraft");
    let copy = dir.file("backup/card.vectorcraft");
    let saved = dir.file("parent.vectorcraft");
    let pixels = crate::tests_links::png(600, 300, RED);
    for folder in ["primary", "backup"] {
        write(&dir.file(&format!("{folder}/photo.png")), &pixels);
    }
    let mut s = session();
    crate::tests_links::place(&mut s, &dir.file("primary/photo.png"));
    save(&mut s, &card);
    let card_bytes = std::fs::read(&card).unwrap();
    write(&copy, &card_bytes);

    let mut s = session();
    let id = place(&mut s, &card);
    let hidden = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].clone();
    s.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    let duplicate = place(&mut s, &copy);
    s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    assert_eq!(placed(&s, duplicate).key, format!("{} 2", placed(&s, id).key));
    save(&mut s, &saved);
    std::fs::remove_file(&card).unwrap();
    std::fs::remove_file(&copy).unwrap();
    open(&mut s, &saved);

    let (_, warnings) = print_image_resolution(&mut s);
    assert!(warnings.contains("placed document output as its preview"), "{warnings}");
    write(&copy, &card_bytes);
    let (full_size, warnings) = print_image_resolution(&mut s);
    assert!(full_size && !warnings.contains("as its preview"), "{warnings}");
}

/// A placed file that is gone and prints from an equal file in another folder shows the image that only its own
/// folder has, also after the project moved, and the one that only the folder of the equal file has.
#[test]
fn printing_from_an_equal_file_reads_the_image_in_the_folder_of_the_missing_one() {
    let dir = Folder::new("print-equal-file-own-image");
    let photo = dir.file("original/primary/photo.png");
    let card = dir.file("original/primary/card.vectorcraft");
    let copy = dir.file("original/backup/card.vectorcraft");
    let pixels = crate::tests_links::png(600, 300, RED);
    write(&photo, &pixels);
    let mut s = session();
    crate::tests_links::place(&mut s, &photo);
    save(&mut s, &card);
    let card_bytes = std::fs::read(&card).unwrap();
    write(&copy, &card_bytes);

    let mut s = session();
    let id = place(&mut s, &card);
    let hidden = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].clone();
    s.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    let duplicate = place(&mut s, &copy);
    s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    assert_eq!(placed(&s, duplicate).key, format!("{} 2", placed(&s, id).key));
    save(&mut s, &dir.file("original/parent.vectorcraft"));
    for path in [&card, &copy, &photo] {
        std::fs::remove_file(path).unwrap();
    }
    std::fs::rename(dir.file("original"), dir.file("moved")).unwrap();
    open(&mut s, &dir.file("moved/parent.vectorcraft"));
    write(&dir.file("moved/backup/card.vectorcraft"), &card_bytes);

    let (full_size, warnings) = print_image_resolution(&mut s);
    assert!(!full_size && warnings.contains("linked image output as its preview"), "no image: {warnings}");
    for folder in ["primary", "backup"] {
        let image = dir.file(&format!("moved/{folder}/photo.png"));
        write(&image, &pixels);
        let (full_size, warnings) = print_image_resolution(&mut s);
        assert!(full_size && !warnings.contains("as its preview"), "{folder}: {warnings}");
        std::fs::remove_file(&image).unwrap();
    }
}

#[cfg(windows)]
#[test]
// test-lint: allow never-run Windows only; windows-tests.yml runs it every day on main
fn print_preview_recovers_a_nested_image_after_a_locked_copy_becomes_readable() {
    use crate::cmd::print::{PreviewArtCache, preview_with_art};
    use std::os::windows::fs::OpenOptionsExt;

    let dir = Folder::new("print-locked-enclosing-copy");
    let photo = dir.file("primary/photo.png");
    let primary = dir.file("primary/card.vectorcraft");
    let copy = dir.file("backup/card.vectorcraft");
    let saved = dir.file("job.vectorcraft");
    let pixels = crate::tests_links::png(600, 300, RED);
    write(&photo, &pixels);
    let mut child = session();
    crate::tests_links::place(&mut child, &photo);
    save(&mut child, &primary);
    write(&copy, &std::fs::read(&primary).unwrap());
    let mut job = session();
    let id = place(&mut job, &primary);
    let hidden = job.execute("layer.new", &json!({"top": true})).unwrap()["id"].clone();
    job.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    let duplicate = place(&mut job, &copy);
    assert_eq!(placed(&job, duplicate).key, format!("{} 2", placed(&job, id).key));
    job.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    save(&mut job, &saved);
    std::fs::remove_file(&photo).unwrap();
    write(&dir.file("backup/photo.png"), &pixels);
    let locked = std::fs::OpenOptions::new().read(true).share_mode(0).open(&copy).unwrap();

    let params = json!({});
    let warning = "linked image output as its preview";
    let mut cache = PreviewArtCache::default();
    let (before, _) = preview_with_art(&job, &params, &mut cache).unwrap();
    assert!(before["warnings"].to_string().contains(warning));
    assert!(!cache.submission_link_check().unwrap()());
    drop(locked);
    assert!(!cache.invalidate_changed_links(job.active()), "unlocking leaves file metadata unchanged");
    assert!(cache.submission_link_check().unwrap()());
    cache.clear();
    let (after, _) = preview_with_art(&job, &params, &mut cache).unwrap();
    assert!(!after["warnings"].to_string().contains(warning), "{after}");
}

#[test]
fn printing_keeps_verified_art_when_the_same_file_is_placed_directly_and_nested() {
    use crate::tests_links::png;

    let primary = Folder::new("print-repeated-placement-primary");
    let backup = Folder::new("print-repeated-placement-backup");
    let photo = primary.file("photo.png");
    let photo_copy = backup.file("photo.png");
    let child = primary.file("child.vectorcraft");
    let child_copy = backup.file("child.vectorcraft");
    let card = backup.file("card.vectorcraft");
    let saved = backup.file("parent.vectorcraft");

    let pixels = png(600, 300, RED);
    write(&photo, &pixels);
    let mut s = session();
    crate::tests_links::place(&mut s, &photo);
    save(&mut s, &child);
    let child_bytes = std::fs::read(&child).unwrap();
    write(&child_copy, &child_bytes);

    let mut s = session();
    place(&mut s, &child_copy);
    save(&mut s, &card);
    let card_bytes = std::fs::read(&card).unwrap();

    let mut s = session();
    let direct = place(&mut s, &child_copy);
    place(&mut s, &card);
    save(&mut s, &saved);
    for path in [&child_copy, &card] {
        std::fs::remove_file(path).unwrap();
    }
    open(&mut s, &saved);
    assert!(s.doc().unwrap().doc.images[&placed(&s, direct).key].is_proxy());

    write(&child_copy, &child_bytes);
    write(&card, &card_bytes);
    write(&photo, &png(600, 300, BLUE));
    write(&photo_copy, &pixels);
    let reply = s.execute("file.print", &json!({})).unwrap();
    assert!(!reply["warnings"].to_string().contains("output as its preview"), "{reply:?}");
    let (output, _) = crate::cmd::fileio::page_document(&decode(&reply), 0, &Default::default()).unwrap();
    let mut widths = vec![];
    output.visit_images(|_, image| widths.push(image.width));
    assert!(widths.len() >= 2 && widths.iter().all(|&width| width > vectorcraft_doc::links::PROXY_SIZE), "{widths:?}");
}

#[test]
fn recovered_nested_placements_keep_their_brushes_and_composite_fonts_in_png() {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    use vectorcraft_doc::{CompositeFont, CompositePart, CompositeParts};

    let dir = Folder::new("recovered-nested-resources");
    let leaf = dir.file("leaf.vectorcraft");
    let wrapper = dir.file("wrapper.vectorcraft");
    let parent = dir.file("parent.vectorcraft");
    let mut d = Document::new(100.0, 80.0);
    let mut part = CompositePart::new(vectorcraft_text::FALLBACK_FAMILY, "Regular");
    part.baseline = 40.0;
    d.composite_fonts.push(CompositeFont { name: "Source font".into(), parts: CompositeParts::all(part), custom: Vec::new() });
    let style = CharStyle { font_family: "Source font".into(), size: 30.0, fill: Paint::solid(Color::rgb8(0, 0, 255)), ..Default::default() };
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point((10.0, 65.0).into(), "HH", style))));
    let brush_art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 12.0, 12.0)), look(RED));
    vectorcraft_brush::store(
        &mut d,
        &[vectorcraft_brush::Brush {
            name: "Source brush".into(),
            kind: vectorcraft_brush::BrushKind::Scatter(vectorcraft_brush::Scatter {
                art: brush_art,
                colorization: vectorcraft_brush::Colorization::None,
                ..Default::default()
            }),
        }],
    );
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("Source brush".into());
    let stroke = Node::path(d.alloc_id(), shapes::line((10.0, 12.0).into(), (90.0, 12.0).into()), appearance);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, text).unwrap();
    d.insert(Some(layer), 1, stroke).unwrap();
    let leaf_bytes = vectorcraft_format::save_file(&d);
    write(&leaf, &leaf_bytes);

    let mut card = session();
    place(&mut card, &leaf);
    save(&mut card, &wrapper);
    let wrapper_bytes = std::fs::read(&wrapper).unwrap();
    let mut s = session();
    let id = place(&mut s, &wrapper);
    let png = |s: &mut Session| {
        let out = s.execute("document.serialize", &json!({"format": "png", "ppi": 72})).unwrap();
        image::load_from_memory(&decode(&out)).unwrap().into_rgba8()
    };
    let original = png(&mut s);
    assert!(original.pixels().any(|p| p[0] > 200 && p[2] < 50 && p[3] > 200), "the custom brush paints red");
    assert!(original.pixels().any(|p| p[2] > 200 && p[0] < 50 && p[3] > 200), "the composite font draws blue glyphs");
    save(&mut s, &parent);
    std::fs::remove_file(&wrapper).unwrap();
    std::fs::remove_file(&leaf).unwrap();
    open(&mut s, &parent);
    assert!(s.doc().unwrap().doc.images[&placed(&s, id).key].is_proxy());
    write(&leaf, &leaf_bytes);
    write(&wrapper, &wrapper_bytes);

    let restored = png(&mut s);
    assert!(restored == original, "the recovered PNG must preserve the brush and glyph positions");
}

/// The JSON of a `.vectorcraft` file (the data after it left out).
fn file_json(bytes: &[u8]) -> Value {
    let end = bytes.windows(vectorcraft_format::BLOB_MAGIC.len()).position(|w| w == vectorcraft_format::BLOB_MAGIC).unwrap_or(bytes.len());
    serde_json::from_slice(&bytes[..end]).unwrap()
}

#[test]
fn a_document_places_linked_by_default_at_its_artboard_size() {
    let dir = Folder::new("placed-basic");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    let p = placed(&s, id);
    assert!((p.width - 100.0).abs() < 1e-6 && (p.height - 50.0).abs() < 1e-6, "{p:?}");
    assert_eq!(bounds(&s, id), Rect::new(150.0, 125.0, 250.0, 175.0));
    assert_eq!((p.link.path.as_str(), p.link.page), (src.as_str(), Some(1)));
    let n = s.doc().unwrap().doc.node(id).unwrap();
    assert_eq!((n.name.as_deref(), n.kind_label()), (Some("logo.vectorcraft"), "Placed Document"));
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    // It moves and scales like any object.
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert_eq!(bounds(&s, id), Rect::new(160.0, 125.0, 260.0, 175.0));
    // Its art's bounds instead of the artboard.
    let mut d = Document::new(100.0, 50.0);
    let layer = d.layers[0].id;
    let id2 = d.alloc_id();
    d.insert(Some(layer), 0, Node::path(id2, shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 30.0)), look(RED))).unwrap();
    let small = dir.file("small.vectorcraft");
    write(&small, &vectorcraft_format::save_file(&d));
    let r = s.execute("file.place", &json!({"path": small, "crop": "bounding", "at": [200, 150]})).unwrap();
    let p = placed(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    assert!(p.bounding && (p.width - 30.0).abs() < 1e-6 && (p.height - 20.0).abs() < 1e-6, "{p:?}");
}

#[test]
fn without_link_or_a_file_a_document_places_as_an_editable_copy() {
    let dir = Folder::new("placed-copy");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let data = vectorcraft_format::base64_encode(&std::fs::read(&src).unwrap());
    for p in [json!({"path": src, "link": false}), json!({"name": "logo.vectorcraft", "dataBase64": data})] {
        let r = s.execute("file.place", &p).unwrap();
        assert_eq!(r["linked"], false, "{r}");
        let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
        assert_eq!(n.kind_label(), "Clip Group", "{p}");
    }
    assert!(!s.doc().unwrap().doc.has_placed());
}

/// The parts of a placed document never knock each other out, so Object › Expand and Break Link
/// leave translucent art that overlaps in it drawing as it did, with Knockout Group On or neutral
/// in a knockout group.
#[test]
fn an_editable_copy_of_a_document_with_a_knockout_group_draws_the_same() {
    use vectorcraft_doc::Knockout;
    let dir = Folder::new("placed-knockout");
    let src = dir.file("overlap.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    let layer = d.layers[0].id;
    for (i, (x, rgb)) in [(10.0, RED), (40.0, BLUE)].into_iter().enumerate() {
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 5.0, x + 50.0, 45.0)), look(rgb));
        n.opacity = 0.5;
        d.insert(Some(layer), i, n).unwrap();
    }
    write(&src, &vectorcraft_format::save_file(&d));
    for command in ["object.expand", "links.embed"] {
        for grouped in [false, true] {
            let what = format!("{command}, in a knockout group: {grouped}");
            let mut s = session();
            let id = place(&mut s, &src);
            let mut holder = id;
            if grouped {
                holder = NodeId(s.execute("object.group", &json!({"ids": [id.0]})).unwrap()["id"].as_u64().unwrap());
            }
            s.execute("transparency.set", &json!({"ids": [holder.0], "knockout": "on"})).unwrap();
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            // Where the squares overlap, and the blue one alone.
            let shown = |s: &Session| {
                let d = &s.doc().unwrap().doc;
                [200.0, 230.0].map(|x| colour_at(d, Rect::new(x - 2.0, 148.0, x + 2.0, 152.0)))
            };
            let before = shown(&s);
            assert!(!near(before[0], before[1]), "{what}: the red square shows through the blue one: {before:?}");
            s.execute(command, &json!({})).unwrap();
            let group = s.doc().unwrap().doc.node(id).unwrap();
            assert_eq!((group.kind_label(), group.knockout), ("Clip Group", Knockout::Off), "{what}");
            for (got, want) in shown(&s).into_iter().zip(before) {
                assert!(near(got, want), "{what}: {got:?}, want {want:?}");
            }
        }
    }
}

/// Break Link where a placed document is stored gives a neutral one Knockout Group Off in a symbol's
/// art, which an instance in a knockout group draws too. It stays neutral in a group with the setting
/// off, in a pattern's tile and in opacity-mask art.
#[test]
fn an_editable_copy_in_stored_art_gets_the_knockout_it_needs() {
    use std::sync::Arc;
    use vectorcraft_doc::Knockout::{Neutral, Off, On};
    let dir = Folder::new("placed-stored-knockout");
    let src = dir.file("art.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    for (stored, want) in [("symbol", Off), ("group in a symbol", Neutral), ("pattern", Neutral), ("opacity mask", Neutral)] {
        let mut s = session();
        let id = place(&mut s, &src);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let art = d.node(id).unwrap().clone();
        d.remove(id).unwrap();
        let mut owner = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(BLUE));
        match stored {
            "pattern" => d.patterns.push(vectorcraft_doc::PatternDef::new("Stored", vec![Arc::new(art)])),
            "opacity mask" => owner.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true))),
            _ => {
                let mut root = Node::group(d.alloc_id(), vec![Arc::new(art)]);
                root.knockout = if stored == "symbol" { Neutral } else { Off };
                d.symbols.push(vectorcraft_doc::Symbol { name: "Stored".into(), art: Arc::new(root), dynamic: false });
            }
        }
        let mut around = Node::group(d.alloc_id(), vec![Arc::new(owner)]);
        around.knockout = On;
        d.insert(Some(d.layers[0].id), 0, around).unwrap();
        let r = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
        assert_eq!(r["embedded"], json!([id.0]), "{stored}: {r}");
        let copy = s.doc().unwrap().doc.stored_node(id).unwrap().0;
        assert_eq!((copy.kind_label(), copy.knockout), ("Clip Group", want), "{stored}");
    }
}

/// The looks [`layer_look_source`] gives its layer.
const LAYER_LOOKS: [&str; 5] = ["blend", "shadow", "scale", "mask", "fill"];

/// A 100×80 pt document at `path`: a blue rectangle, and above it a locked layer `Look` that holds
/// two overlapping red squares and has the look `kind`, one of [`LAYER_LOOKS`] or none. Returns the
/// document.
fn layer_look_source(path: &str, kind: Option<&str>) -> Document {
    use vectorcraft_doc::{Effect, LayerColor, OpacityMask};

    let mut d = Document::new(100.0, 80.0);
    let square = |d: &mut Document, r: Rect, c: [u8; 3]| Node::path(d.alloc_id(), shapes::rectangle(r), look(c));
    let below = square(&mut d, Rect::new(0.0, 30.0, 100.0, 80.0), [80, 140, 230]);
    let bottom = d.layers[0].id;
    d.insert(Some(bottom), 0, below).unwrap();
    let mut layer = Node::layer(d.alloc_id(), "Look", LayerColor::Preset(1));
    let squares = [Rect::new(10.0, 10.0, 40.0, 40.0), Rect::new(25.0, 25.0, 60.0, 60.0)];
    *layer.children_mut().unwrap() = squares.map(|r| std::sync::Arc::new(square(&mut d, r, RED))).into();
    layer.locked = true;
    match kind {
        Some("blend") => (layer.opacity, layer.blend) = (0.5, vectorcraft_color::BlendMode::Multiply),
        Some("shadow") => {
            let params = json!({"mode": "normal", "opacity": 100, "x": 20, "y": 10, "blur": 0, "color": "#000000"});
            layer.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
        }
        Some("scale") => {
            // About the center of all the art of the layer.
            let params = json!({"scaleH": 50, "scaleV": 50});
            layer.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
        }
        Some("mask") => {
            let art = square(&mut d, Rect::new(20.0, 20.0, 50.0, 50.0), [255, 255, 255]);
            layer = layer.with_mask(Some(Box::new(OpacityMask::new(art, true))));
        }
        Some("fill") => layer.appearance.set_fill(Paint::solid(Color::rgb(0.0, 1.0, 0.0))),
        Some(other) => panic!("no look `{other}`"),
        None => {}
    }
    d.layers.push(std::sync::Arc::new(layer));
    write(path, &vectorcraft_format::save_file(&d));
    d
}

/// A session with an empty 100×80 pt document.
fn page_session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    s
}

/// The first artboard of the active document as an export draws it, 1 px per point.
fn page_picture(s: &mut Session) -> Vec<u8> {
    let png = decode(&s.execute("document.serialize", &json!({"format": "png", "ppi": 72})).unwrap());
    image::load_from_memory(&png).unwrap().into_rgba8().into_raw()
}

/// The file at `path` opened, drawn by [`page_picture`].
fn opened_picture(path: &str) -> Vec<u8> {
    let mut s = Session::new();
    open(&mut s, path);
    page_picture(&mut s)
}

/// The largest difference between a channel of `a` and that of `b`.
fn largest_change(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len(), "the same size");
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
}

/// The groups named `Look` in the object `id`.
fn look_groups(s: &Session, id: &Value) -> Vec<Node> {
    let mut found = vec![];
    s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().walk(&mut |n| {
        if n.name.as_deref() == Some("Look") {
            assert!(matches!(n.kind, NodeKind::Group { .. }), "{:?}", n.kind);
            found.push(n.clone());
        }
    });
    found
}

/// A layer with a look of its own keeps it, on a group with the layer's name, in the copy
/// `link: false` places, in a linked placed document and in the copy Break Link makes of that. Each
/// draws as the opened file does, and one undo takes the placed copy away.
#[test]
fn placed_art_keeps_the_look_of_its_layer() {
    let dir = Folder::new("placed-layer-look");
    let plain = dir.file("plain.vectorcraft");
    layer_look_source(&plain, None);
    let plain = opened_picture(&plain);
    for kind in LAYER_LOOKS {
        let src = dir.file(&format!("{kind}.vectorcraft"));
        let source = layer_look_source(&src, Some(kind));
        let layer = &source.layers[1];
        let want = opened_picture(&src);
        assert!(largest_change(&want, &plain) > 60, "{kind}: the look shows in the opened file");
        let check = |s: &mut Session, id: &Value, what: &str| {
            let change = largest_change(&page_picture(s), &want);
            assert!(change <= 3, "{kind}, {what}: drawn {change} off the opened file");
            let groups = look_groups(s, id);
            assert_eq!(groups.len(), 1, "{kind}, {what}");
            let g = &groups[0];
            assert_eq!((g.opacity, g.blend, g.locked), (layer.opacity, layer.blend, false), "{kind}, {what}");
            assert_eq!(g.appearance.items, layer.appearance.items, "{kind}, {what}");
            let effects = |n: &Node| n.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
            assert_eq!(effects(g), effects(layer), "{kind}, {what}");
            assert_eq!(g.extras().mask.is_some(), kind == "mask", "{kind}, {what}");
            assert_eq!(g.children().unwrap().len(), 2, "{kind}, {what}");
        };

        let mut s = page_session();
        let empty = page_picture(&mut s);
        let r = s.execute("file.place", &json!({"path": src, "link": false})).unwrap();
        check(&mut s, &r["ids"][0], "a copy");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(changed_pixels(&page_picture(&mut s), &empty), (0, None), "{kind}: one undo step");

        let mut s = page_session();
        let r = s.execute("file.place", &json!({"path": src})).unwrap();
        assert_eq!(r["linked"], true, "{r}");
        let change = largest_change(&page_picture(&mut s), &want);
        assert!(change <= 3, "{kind}, linked: drawn {change} off the opened file");
        let r = s.execute("links.embed", &json!({"ids": r["ids"]})).unwrap();
        check(&mut s, &r["embedded"][0], "Break Link");
    }
}

/// A gradient mesh in the CMYK tints of an ink is still that mesh in the saved editing data beside a file
/// that defines the ink in RGB, whichever of the two is placed first, also when the other file has the ink
/// in the tints of a gradient alone. Those keep their RGB tints.
#[test]
fn a_placed_rgb_ink_leaves_a_mesh_in_its_cmyk_tints_editable() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{GradientMesh, MeshPoint};
    let dir = Folder::new("placed-rgb-ink-beside-mesh");
    let (ink, rgb) = (Color::cmyk(1.0, 0.7, 0.0, 0.1), Color::rgb(0.0, 0.25, 0.75));
    let file = |name: &str, source: Option<Color>, art: &dyn Fn(&Document) -> Node| {
        let mut d = Document::new_with_mode(200.0, 200.0, vectorcraft_doc::ColorMode::Cmyk);
        d.swatches.push(vectorcraft_color::Swatch { name: "Quay Ink".into(), paint: Paint::solid(ink), global: true, spot: true });
        assert!(source.is_none_or(|rgb| d.set_tint_source("Quay Ink", rgb)));
        let mut n = art(&d);
        n.id = d.alloc_id();
        d.insert(d.default_layer(), 0, n).unwrap();
        let path = dir.file(name);
        write(&path, &vectorcraft_format::save_file(&d));
        path
    };
    let tints = [1.0, 0.5, 0.25, 0.75];
    let mesh = file("mesh.vectorcraft", None, &|d| {
        let corners = [(20.0, 20.0), (120.0, 20.0), (20.0, 120.0), (120.0, 120.0)];
        let points = corners.iter().zip(tints).map(|(&(x, y), tint)| {
            let mut p = MeshPoint::new(craft_geom::Point::new(x, y), Color::WHITE, 1.0, Default::default());
            p.set_paint(&d.tint_paint("Quay Ink", tint).unwrap());
            p
        });
        Node::new(NodeId(0), NodeKind::Mesh(GradientMesh { rows: 1, cols: 1, points: points.collect() }))
    });
    let filled = |fill: Paint| Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::basic(fill, Paint::None, 0.0));
    let full = file("full.vectorcraft", Some(rgb), &|d| filled(d.tint_paint("Quay Ink", 1.0).unwrap()));
    let fade = file("fade.vectorcraft", Some(rgb), &|d| {
        let stop = |at, tint| GradientStop { swatch: Some("Quay Ink".into()), tint, ..GradientStop::new(at, rgb.tinted(tint)) };
        let mut g = Gradient::new(GradientKind::Linear, vec![stop(0.0, 0.8), stop(1.0, 0.2)]);
        assert!(d.source_stops(&mut g));
        filled(Paint::Gradient(Box::new(GradientPaint::new(g))))
    });
    for (what, first, second) in
        [("mesh, full ink", &mesh, &full), ("full ink, mesh", &full, &mesh), ("mesh, gradient", &mesh, &fade), ("gradient, mesh", &fade, &mesh)]
    {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        for path in [first, second] {
            s.execute("file.place", &json!({"path": path, "link": false})).unwrap();
        }
        let saved = vectorcraft_eps::export_ai_editing(&s.doc().unwrap().doc, &Default::default()).unwrap();
        let back = vectorcraft_eps::ai_alone(&saved.program).unwrap().0;
        let (mut meshes, mut stops) = (vec![], vec![]);
        back.walk(|n| match &n.kind {
            NodeKind::Mesh(m) => meshes.push(m.points.iter().map(|p| p.color.to_rgb()).collect::<Vec<_>>()),
            _ => {
                if let Paint::Gradient(g) = n.appearance.fill_paint() {
                    stops.extend(g.gradient.stops.iter().map(|s| s.color.to_rgb()));
                }
            }
        });
        let alike = |got: &[[f32; 3]], want: &[Color]| {
            got.len() == want.len() && got.iter().zip(want).all(|(a, b)| a.iter().zip(b.to_rgb()).all(|(a, b)| (a - b).abs() < 0.01))
        };
        assert_eq!(meshes.len(), 1, "{what}: {:?}", saved.warnings);
        assert!(alike(&meshes[0], &tints.map(|t| ink.tinted(t))), "{what}: {meshes:?}");
        if what.contains("gradient") {
            assert!(alike(&stops, &[0.8, 0.2].map(|t| rgb.tinted(t))), "{what}: {stops:?}");
        }
        assert_eq!(back.tint_paint("Quay Ink", 0.3).and_then(|p| p.color()), Some(rgb.tinted(0.3)), "{what}: a new tint");
    }
}

/// The objects of a layer without a look of its own are placed without a group for the layer.
#[test]
fn a_layer_without_a_look_places_as_its_objects() {
    let dir = Folder::new("placed-plain-layer");
    let src = dir.file("plain.vectorcraft");
    layer_look_source(&src, None);
    let mut s = page_session();
    let r = s.execute("file.place", &json!({"path": src, "link": false})).unwrap();
    assert!(look_groups(&s, &r["ids"][0]).is_empty(), "no group for the layer");
    let mut held = (0, 0);
    s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().walk(&mut |n| match n.kind {
        NodeKind::Group { .. } => held.0 += 1,
        NodeKind::Path { .. } => held.1 += 1,
        _ => {}
    });
    assert_eq!(held, (1, 4), "the placed clip group with its clipping path, the rectangle and both squares");
}

/// An artboard cuts a layer with a look and the art draws as in the opened file. A layer with an
/// opacity, or with a hidden effect, keeps the objects on the artboard. One with an effect that shows
/// keeps those beside it too: one casts a shadow on the artboard, and all of them set the center a
/// Transform effect scales about. A layer that has all its art beside the artboard gives no group.
#[test]
fn an_artboard_cuts_the_art_of_a_layer_with_a_look() {
    let dir = Folder::new("placed-cut-layer-look");
    for (kind, shown, held) in [("blend", true, 2), ("shadow", false, 2), ("shadow", true, 4), ("scale", true, 4)] {
        let src = dir.file(&format!("cut-{kind}-{shown}.vectorcraft"));
        let mut d = layer_look_source(&src, Some(kind));
        for effect in &mut std::sync::Arc::make_mut(&mut d.layers[1]).appearance.effects {
            effect.visible = shown;
        }
        for r in [Rect::new(-15.0, 45.0, -5.0, 65.0), Rect::new(300.0, 10.0, 320.0, 30.0)] {
            let n = Node::path(d.alloc_id(), shapes::rectangle(r), look(RED));
            std::sync::Arc::make_mut(&mut d.layers[1]).children_mut().unwrap().push(std::sync::Arc::new(n));
        }
        let far = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(300.0, 50.0, 320.0, 70.0)), look(RED));
        let mut away = Node::layer(d.alloc_id(), "Away", vectorcraft_doc::LayerColor::Preset(2));
        away.opacity = 0.5;
        away.children_mut().unwrap().push(std::sync::Arc::new(far));
        d.layers.push(std::sync::Arc::new(away));
        write(&src, &vectorcraft_format::save_file(&d));

        let mut s = page_session();
        let r = s.execute("file.place", &json!({"path": src, "link": false})).unwrap();
        let kept: Vec<usize> = look_groups(&s, &r["ids"][0]).iter().map(|g| g.children().unwrap().len()).collect();
        assert_eq!(kept, [held], "{kind}, shown: {shown}");
        let mut away = 0;
        s.doc().unwrap().doc.walk(|n| away += usize::from(n.name.as_deref() == Some("Away")));
        assert_eq!(away, 0, "{kind}: the layer with all its art beside the artboard");
        let change = largest_change(&page_picture(&mut s), &opened_picture(&src));
        assert!(change <= 3, "{kind}: drawn {change} off the opened file");
    }
}

/// A layer with a shadow comes in with its objects beside the artboard. When one of them would lie
/// outside the canvas where the artboard is placed, that one is left out with a warning, and the others stay.
#[test]
fn a_layer_with_a_look_is_placed_without_its_objects_past_the_canvas() {
    let dir = Folder::new("placed-far-layer-look");
    let src = dir.file("far.vectorcraft");
    let mut d = layer_look_source(&src, Some("shadow"));
    let far = Rect::new(vectorcraft_doc::MAX_COORD - 100.0, 10.0, vectorcraft_doc::MAX_COORD - 50.0, 30.0);
    for r in [Rect::new(300.0, 10.0, 320.0, 30.0), far] {
        let n = Node::path(d.alloc_id(), shapes::rectangle(r), look(RED));
        std::sync::Arc::make_mut(&mut d.layers[1]).children_mut().unwrap().push(std::sync::Arc::new(n));
    }
    write(&src, &vectorcraft_format::save_file(&d));

    for (x, held, warnings) in
        [(50.0, 4, json!([])), (1000.0, 3, json!(["1 object beside the artboard was left out: it would lie outside the canvas"]))]
    {
        let mut s = page_session();
        let r = s.execute("file.place", &json!({"path": src, "link": false, "at": [x, 40]})).unwrap();
        let kept: Vec<usize> = look_groups(&s, &r["ids"][0]).iter().map(|g| g.children().unwrap().len()).collect();
        assert_eq!((kept, &r["warnings"]), (vec![held], &warnings), "at {x}");
    }
}

/// Writes to `path` a document whose layer with a shadow holds only `objects`.
fn shadow_layer_source(path: &str, objects: impl FnOnce(&mut Document) -> Vec<Node>) {
    let mut d = layer_look_source(path, Some("shadow"));
    let objects: Vec<_> = objects(&mut d).into_iter().map(std::sync::Arc::new).collect();
    *std::sync::Arc::make_mut(&mut d.layers[1]).children_mut().unwrap() = objects;
    write(path, &vectorcraft_format::save_file(&d));
}

/// Red squares of `d` whose left edges are at `lefts`.
fn squares_at(d: &mut Document, lefts: &[f64]) -> Vec<Node> {
    lefts.iter().map(|&x| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), look(RED))).collect()
}

/// An object past the canvas is also taken out of a group in the layer that reaches the artboard, with
/// the one directly in the layer. A group with no object on the artboard, also one with a shadow and a Live
/// Paint group, is left out whole when it reaches past the canvas.
#[test]
fn groups_in_a_layer_with_a_look_are_placed_without_their_objects_past_the_canvas() {
    const FAR: f64 = vectorcraft_doc::MAX_COORD - 100.0;
    let dir = Folder::new("placed-far-subgroup");
    let src = dir.file("far.vectorcraft");
    shadow_layer_source(&src, |d| {
        let mut objects = squares_at(d, &[10.0, FAR]);
        for lefts in [&[30.0, 300.0, FAR][..], &[400.0, FAR]] {
            let members = squares_at(d, lefts).into_iter().map(std::sync::Arc::new).collect();
            objects.push(Node::group(d.alloc_id(), members));
        }
        let [mut shaded, mut sources] = [(); 2].map(|()| {
            let members = squares_at(d, &[400.0, FAR]).into_iter().map(std::sync::Arc::new).collect();
            Node::group(d.alloc_id(), members)
        });
        shaded.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
        sources.name = Some(vectorcraft_doc::live_paint::SOURCES_NAME.into());
        let mut live = Node::group(d.alloc_id(), vec![std::sync::Arc::new(sources)]);
        live.name = Some(vectorcraft_doc::live_paint::LIVE_PAINT_NAME.into());
        objects.extend([shaded, live]);
        objects
    });
    let mut s = page_session();
    let r = s.execute("file.place", &json!({"path": src, "link": false, "at": [1000, 40]})).unwrap();
    assert_eq!(r["warnings"], json!(["5 objects beside the artboard were left out: they would lie outside the canvas"]));
    let groups = look_groups(&s, &r["ids"][0]);
    let held: Vec<Option<usize>> = groups.iter().flat_map(|g| g.children().unwrap()).map(|n| n.children().map(Vec::len)).collect();
    assert_eq!(held, [None, Some(2)], "the square and the group with a square on the artboard");
}

/// The place is refused, and nothing is left out, for a layer whose objects all lie beside the artboard, on
/// both sides of it, for a group in the layer whose own effect can draw an object past the canvas on the
/// artboard, and for a Live Paint group in the layer, whose objects are the parts of one object.
#[test]
fn objects_past_the_canvas_that_the_artboard_can_show_are_not_left_out() {
    const FAR: f64 = vectorcraft_doc::MAX_COORD - 100.0;
    let dir = Folder::new("placed-far-kept");
    for case in ["all beside", "group with an effect", "Live Paint group"] {
        let src = dir.file(&format!("{case}.vectorcraft"));
        shadow_layer_source(&src, |d| {
            if case == "all beside" {
                return squares_at(d, &[-100.0, FAR]);
            }
            let members = squares_at(d, &[10.0, FAR]).into_iter().map(std::sync::Arc::new).collect();
            let mut group = Node::group(d.alloc_id(), members);
            if case == "Live Paint group" {
                group.name = Some(vectorcraft_doc::live_paint::SOURCES_NAME.into());
                let mut live = Node::group(d.alloc_id(), vec![std::sync::Arc::new(group)]);
                live.name = Some(vectorcraft_doc::live_paint::LIVE_PAINT_NAME.into());
                return vec![live];
            }
            let params = json!({"moveH": -FAR, "copies": 1});
            group.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            vec![group]
        });
        let e = page_session().execute("file.place", &json!({"path": src, "link": false, "at": [1000, 40]})).unwrap_err().to_string();
        assert!(e.contains("outside the canvas"), "{case}: {e}");
    }
}

/// A file placed at its art's bounds has the size of its objects: a shadow of their layer adds
/// nothing, and the copy Break Link makes keeps the objects at their size.
#[test]
fn the_shadow_of_a_layer_leaves_the_size_of_a_file_placed_at_its_bounds() {
    let dir = Folder::new("placed-bounds-layer-look");
    let src = dir.file("bounds.vectorcraft");
    let mut d = layer_look_source(&src, Some("shadow"));
    d.layers.remove(0);
    write(&src, &vectorcraft_format::save_file(&d));
    let mut s = page_session();
    let r = s.execute("file.place", &json!({"path": src, "crop": "bounding"})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let p = placed(&s, id);
    assert!(p.bounding && (p.width - 50.0).abs() < 1e-6 && (p.height - 50.0).abs() < 1e-6, "{p:?}");
    s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    let groups = look_groups(&s, &r["ids"][0]);
    let sizes: Vec<f64> = groups.iter().flat_map(|g| g.children().unwrap()).map(|n| n.geometric_bounds().unwrap().width()).collect();
    assert_eq!(sizes.len(), 2);
    assert!((sizes[0] - 30.0).abs() < 1e-6 && (sizes[1] - 35.0).abs() < 1e-6, "{sizes:?}");
}

/// The group for a layer's look adds a level to an editable copy: art that then nests too deep is
/// merged with a warning by Break Link and Object › Expand, as File › Place does.
#[test]
fn an_editable_copy_of_deep_art_in_a_layer_with_a_look_is_merged() {
    use vectorcraft_doc::depth::{MAX_DEPTH, merged_note};

    let dir = Folder::new("placed-deep-layer-look");
    let src = dir.file("deep.vectorcraft");
    let mut d = layer_look_source(&src, Some("blend"));
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(70.0, 10.0, 90.0, 30.0)), look(RED));
    // The layer is 1 deep and the square one level short of the limit.
    for _ in 0..MAX_DEPTH - 3 {
        art = Node::group(d.alloc_id(), vec![std::sync::Arc::new(art)]);
    }
    std::sync::Arc::make_mut(&mut d.layers[1]).children_mut().unwrap().push(std::sync::Arc::new(art));
    assert!(!d.too_deep(None), "the file is within the limit");
    write(&src, &vectorcraft_format::save_file(&d));
    let want = opened_picture(&src);
    for command in ["links.embed", "object.expand"] {
        let mut s = page_session();
        let r = s.execute("file.place", &json!({"path": src})).unwrap();
        s.execute("select.set", &json!({"ids": r["ids"]})).unwrap();
        let reply = s.execute(command, &json!({})).unwrap();
        let noted = match command {
            "links.embed" => reply["warnings"] == json!([merged_note()]),
            _ => reply["warning"].as_str().is_some_and(|w| w.contains(&merged_note())),
        };
        assert!(noted, "{command}: {reply}");
        assert!(!s.doc().unwrap().doc.too_deep(None), "{command}");
        let change = largest_change(&page_picture(&mut s), &want);
        assert!(change <= 3, "{command}: drawn {change} off the opened file");
    }
    // A hidden placed document is merged too, and stays hidden.
    let mut s = page_session();
    let r = s.execute("file.place", &json!({"path": src})).unwrap();
    s.execute("object.hide", &json!({"ids": r["ids"]})).unwrap();
    let reply = s.execute("links.embed", &json!({"ids": r["ids"]})).unwrap();
    assert_eq!(reply["warnings"], json!([merged_note()]));
    let copy = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
    assert!(!copy.visible && matches!(copy.kind, NodeKind::Group { .. }), "{:?}", copy.kind);
}

/// The number of RGBA pixels of `a` and `b` that differ, and the index of the first.
fn changed_pixels(a: &[u8], b: &[u8]) -> (usize, Option<usize>) {
    assert_eq!(a.len(), b.len(), "the same size");
    let differs = |i: &usize| a[i * 4..i * 4 + 4] != b[i * 4..i * 4 + 4];
    ((0..a.len() / 4).filter(differs).count(), (0..a.len() / 4).find(differs))
}

/// The appearance of a layer in a placed document's symbol draws without the layer's template
/// sublayers in the preview, in raster and vector output and once the file is found again for
/// output. Break Link gives a copy that keeps them.
#[test]
fn placed_symbols_draw_without_their_template_sublayers() {
    let dir = Folder::new("placed-template-sublayers");
    for look_id in ["fill", "distort.transform"] {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|sublayer| {
            let src = dir.file("card.vectorcraft");
            let parent = dir.file("parent.vectorcraft");
            dressed_symbol_source(&src, look_id, sublayer);
            let bytes = std::fs::read(&src).unwrap();
            let mut s = session();
            let id = place(&mut s, &src);
            let key = placed(&s, id).key;
            let pixels = |bytes: &[u8]| image::load_from_memory(bytes).unwrap().into_rgba8().into_raw();
            let preview = pixels(s.doc().unwrap().doc.images[&key].proxy.as_ref().expect("a preview"));
            let png = |s: &mut Session| pixels(&decode(&s.execute("document.serialize", &json!({"format": "png", "ppi": 72})).unwrap()));
            let picture = png(&mut s);
            let pdf = decode(&s.execute("document.serialize", &json!({"format": "pdf"})).unwrap());
            let (page, _) = crate::cmd::fileio::page_document(&pdf, 0, &Default::default()).unwrap();
            let page = vectorcraft_render::Renderer::new().render_region(&page, page.artboards[0].rect, 1.0, true).pixels;

            save(&mut s, &parent);
            std::fs::remove_file(&src).unwrap();
            open(&mut s, &parent);
            assert!(s.doc().unwrap().doc.images[&key].is_proxy());
            write(&src, &bytes);
            assert_eq!(changed_pixels(&png(&mut s), &picture), (0, None), "{look_id}: the file found again draws the same");

            let r = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
            assert_eq!(r["embedded"], json!([id.0]), "{r}");
            let copy = s.doc().unwrap().doc.symbols.iter().find(|sym| sym.name == "Dressed").expect("the symbol").art.clone();
            let mut paths = 0;
            copy.walk(&mut |n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
            assert_eq!(paths, if sublayer == Sublayer::EmptyTemplate { 1 } else { 2 }, "{look_id}: the editable copy");
            [preview, picture, page]
        });
        for (i, output) in ["the preview", "PNG", "PDF"].into_iter().enumerate() {
            assert_eq!(changed_pixels(&template[i], &empty[i]), (0, None), "{look_id}: {output}");
            assert_ne!(changed_pixels(&art[i], &empty[i]), (0, None), "{look_id}: {output} draws an ordinary sublayer");
        }
    }
}

/// A save for a version without placed documents writes editable groups that keep the template
/// sublayers of a placed file's art, symbols and patterns, also once the file is found again.
#[test]
fn a_save_for_an_older_version_keeps_the_template_sublayers_of_placed_files() {
    let dir = Folder::new("placed-template-older");
    let src = dir.file("card.vectorcraft");
    let parent = dir.file("parent.vectorcraft");
    dressed_group_source(&src, "fill", Sublayer::Template);
    let bytes = std::fs::read(&src).unwrap();
    let mut s = session();
    let id = place(&mut s, &src);
    let key = placed(&s, id).key;
    let older = |s: &mut Session| {
        let version = vectorcraft_format::PLACED_SINCE - 1;
        let out = s.execute("document.serialize", &json!({"format": "vectorcraft", "version": version})).unwrap();
        let d = vectorcraft_format::load(&decode(&out)).unwrap();
        assert!(!d.has_placed());
        let name = format!("{}{key}/Dressed", vectorcraft_doc::placed_document::RESOURCE_PREFIX);
        let symbol = &*d.symbols.iter().find(|s| s.name == name).expect("the symbol").art;
        let tile = &*d.pattern(&name).expect("the pattern").art[0];
        [d.node(id).expect("the group"), symbol, tile].map(notes_in)
    };
    assert_eq!(older(&mut s), [1; 3], "the art, symbol and pattern");
    save(&mut s, &parent);
    std::fs::remove_file(&src).unwrap();
    open(&mut s, &parent);
    assert!(s.doc().unwrap().doc.images[&key].is_proxy());
    write(&src, &bytes);
    assert_eq!(older(&mut s), [1; 3], "the art, symbol and pattern of the file found again");
}

/// The warnings of output that shows one or two placed documents, or one linked image, by their
/// previews.
const PLACED_AS_PREVIEW: &str =
    "1 placed document output as its preview: its file can't be found, or changed since it was read (relink or update it)";
const TWO_PLACED_AS_PREVIEWS: &str =
    "2 placed documents output as their previews: their files can't be found, or changed since they were read (relink or update them)";
const IMAGE_AS_PREVIEW: &str = "1 linked image output as its preview: its source is missing, unreadable, or has changed (relink or update it)";

/// A reopened document in `dir` that places two files and links an image, without the files `lost`
/// of `one.vectorcraft`, `two.vectorcraft` and `photo.png`.
fn reopened_without(dir: &Folder, lost: &[&str]) -> Session {
    let mut s = session();
    for name in ["one.vectorcraft", "two.vectorcraft"] {
        let card = dir.file(name);
        star_source(&card, &card);
        place(&mut s, &card);
    }
    let photo = dir.file("photo.png");
    write(&photo, &crate::tests_links::png(600, 300, RED));
    crate::tests_links::place(&mut s, &photo);
    let parent = dir.file("parent.vectorcraft");
    save(&mut s, &parent);
    for name in lost {
        std::fs::remove_file(dir.file(name)).unwrap();
    }
    open(&mut s, &parent);
    s
}

/// A native save says how many placed documents the file holds only as their previews: for a version
/// without placed documents and with Include Linked Files, which names linked images too. Without
/// Include Linked Files a linked image keeps its link and preview whether or not its file is found.
#[test]
fn a_native_save_warns_of_placed_documents_it_holds_only_as_previews() {
    const ONE: &str = "one.vectorcraft";
    const TWO: &str = "two.vectorcraft";
    const PHOTO: &str = "photo.png";
    let older = vectorcraft_format::PLACED_SINCE - 1;
    let newest = vectorcraft_format::LIVE_STAR_SINCE;
    let cases = [
        (vec![], json!([]), json!([])),
        (vec![ONE], json!([PLACED_AS_PREVIEW]), json!([PLACED_AS_PREVIEW])),
        (vec![ONE, TWO], json!([TWO_PLACED_AS_PREVIEWS]), json!([TWO_PLACED_AS_PREVIEWS])),
        (vec![PHOTO], json!([]), json!([IMAGE_AS_PREVIEW])),
        (vec![ONE, PHOTO], json!([PLACED_AS_PREVIEW]), json!([IMAGE_AS_PREVIEW, PLACED_AS_PREVIEW])),
    ];
    for (i, (lost, linked_only, included)) in cases.into_iter().enumerate() {
        let dir = Folder::new(&format!("placed-save-warns-{i}"));
        let mut s = reopened_without(&dir, &lost);
        for (version, include_linked, want) in
            [(older, false, &linked_only), (older, true, &included), (newest, true, &included), (newest, false, &json!([]))]
        {
            let p = json!({"format": "vectorcraft", "version": version, "includeLinked": include_linked});
            let out = s.execute("document.serialize", &p).unwrap();
            assert_eq!(&out["warnings"], want, "without {lost:?}, {p}");
        }
    }
}

/// The ids of the effects of each group with effects in the layers and the brushes' art of the native
/// file `bytes`.
fn effects_of_groups(bytes: &[u8]) -> Vec<Vec<String>> {
    let d = vectorcraft_format::load(bytes).unwrap();
    let brushes = vectorcraft_brush::library(&d).into_iter().filter_map(|b| match b.kind {
        vectorcraft_brush::BrushKind::Art(brush) => Some(std::sync::Arc::new(brush.art)),
        _ => None,
    });
    let mut found = Vec::new();
    for root in d.layers.iter().cloned().chain(brushes) {
        root.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Group { .. }) && !n.appearance.effects.is_empty() {
                found.push(n.appearance.effects.iter().map(|e| e.id.clone()).collect());
            }
        });
    }
    found
}

/// In a file version without placed documents, the group that takes the place of a placed document with a
/// 3D effect and a Pathfinder effect has both, in the layers, in the art of a stored brush and inside a
/// placed file, also with rounded coordinates. The Pathfinder effect is left out where the 3D effect
/// builds no faces: without one, and from art with an image. A clipping path is the frame alone.
#[test]
fn a_save_for_an_older_version_keeps_the_combined_3d_faces_of_placed_documents() {
    let dir = Folder::new("placed-save-faces");
    let shapes_only = dir.file("src.vectorcraft");
    source(&shapes_only, 100.0, 50.0, RED, 1);
    let with_image = dir.file("image.vectorcraft");
    let photo = dir.file("photo.png");
    write(&photo, &crate::tests_links::png(600, 300, RED));
    let mut s = session();
    crate::tests_links::place(&mut s, &photo);
    save(&mut s, &with_image);
    let effect = |id: &str| vectorcraft_doc::Effect { id: id.into(), params: json!({}), visible: true };
    let older = vectorcraft_format::PLACED_SINCE - 1;
    const EXTRUDE: &str = "threeD.extrude";
    const ADD: &str = "pathfinder.add";
    let cases: [(&String, &[&str], &str, &[&str]); _] = [
        (&shapes_only, &[EXTRUDE, ADD], "layer", &[EXTRUDE, ADD]),
        (&shapes_only, &[ADD, EXTRUDE], "layer", &[ADD, EXTRUDE]),
        (&shapes_only, &[EXTRUDE, ADD], "brush", &[EXTRUDE, ADD]),
        (&shapes_only, &[EXTRUDE, ADD], "placed file", &[EXTRUDE, ADD]),
        (&shapes_only, &[EXTRUDE, ADD], "clipping path", &[]),
        (&with_image, &[EXTRUDE, ADD], "layer", &[EXTRUDE]),
        (&with_image, &[EXTRUDE, ADD], "placed file", &[EXTRUDE]),
        (&shapes_only, &[EXTRUDE], "layer", &[EXTRUDE]),
        (&shapes_only, &[ADD], "layer", &[]),
    ];
    for (i, (src, effects, stored, kept)) in cases.into_iter().enumerate() {
        let mut s = session();
        let id = place(&mut s, src);
        s.edit("test", |d, _| {
            d.node_mut(id).unwrap().appearance.effects = effects.iter().map(|id| effect(id)).collect();
            if stored == "brush" {
                let art = d.remove(id).unwrap();
                let kind = vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art: Node::clone(&art), ..Default::default() });
                vectorcraft_brush::store(d, &[vectorcraft_brush::Brush { name: "Placed Art".into(), kind }]);
            } else if stored == "clipping path" {
                let clip = d.remove(id).unwrap();
                let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default());
                let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip, std::sync::Arc::new(art)], clip: true });
                d.insert(Some(d.layers[0].id), 0, group).unwrap();
            }
            Ok(())
        })
        .unwrap();
        if stored == "placed file" {
            let holder = dir.file(&format!("holder-{i}.vectorcraft"));
            save(&mut s, &holder);
            s = session();
            place(&mut s, &holder);
        }
        let want: Vec<Vec<&str>> = if kept.is_empty() { vec![] } else { vec![kept.to_vec()] };
        for precision in [Value::Null, json!(2)] {
            let p = json!({"format": "vectorcraft", "version": older, "precision": precision, "includeLinked": false});
            let out = s.execute("document.serialize", &p).unwrap();
            assert_eq!(out["warnings"], json!([]), "{src} with {effects:?}, in a {stored}");
            assert_eq!(effects_of_groups(&decode(&out)), want, "{src} with {effects:?}, in a {stored}, precision {precision}");
        }
    }
}

/// A save for an older version recovers linked artwork in the original tile of an edited pattern.
#[test]
fn an_older_save_recovers_placed_art_in_the_original_pattern() {
    use std::sync::Arc;
    use vectorcraft_doc::{OpacityMask, PatternDef, PatternEdit, swatches::walk_with_masks};

    for masked in [false, true] {
        let dir = Folder::new(if masked { "placed-original-mask" } else { "placed-original-tile" });
        let (linked, parent, older) = (dir.file("source.vectorcraft"), dir.file("parent.vectorcraft"), dir.file("older.vectorcraft"));
        // Bytes of a file read before stay at hand in the process, so each case has a file of its own.
        source(&linked, 100.0, 50.0, if masked { BLUE } else { RED }, 1);

        let mut s = session();
        let id = place(&mut s, &linked);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let placed = d.remove(id).unwrap();
        let tile = if masked {
            let owner = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look(BLUE));
            Arc::new(owner.with_mask(Some(Box::new(OpacityMask::new((*placed).clone(), true)))))
        } else {
            placed
        };
        let layer = d.add_layer(Some("Pattern edit"));
        d.patterns.push(PatternDef::new("Tile", vec![]));
        d.pattern_edit = Some(PatternEdit { pattern: "Tile".into(), layer, original: Some(PatternDef::new("Tile", vec![tile])) });
        s.execute("document.save", &json!({"path": parent, "preview": false, "pdfCompatible": false})).unwrap();

        let params = json!({
            "path": older, "version": vectorcraft_format::MIN_VERSION, "preview": false, "pdfCompatible": false, "includeLinked": false
        });
        // While the file is missing, the copy has its preview.
        let bytes = std::fs::read(&linked).unwrap();
        std::fs::remove_file(&linked).unwrap();
        s = session();
        open(&mut s, &parent);
        assert_eq!(s.execute("file.saveCopy", &params).unwrap()["warnings"], json!([PLACED_AS_PREVIEW]));

        write(&linked, &bytes);
        s = session();
        open(&mut s, &parent);
        let mut ids = vec![];
        s.doc().unwrap().doc.visit_placed(|node, _| ids.push(node.id));
        assert_eq!(ids, [id]);
        let saved = s.execute("file.saveCopy", &params).unwrap();
        assert_eq!(saved["warnings"], json!([]));
        let saved = vectorcraft_format::load(&std::fs::read(&older).unwrap()).unwrap();
        let original = saved.pattern_edit.as_ref().and_then(|edit| edit.original.as_ref()).expect("the original tile");
        let (mut paths, mut images) = (0, 0);
        for root in &original.art {
            walk_with_masks(root, &mut |n| match n.kind {
                NodeKind::Path { .. } => paths += 1,
                NodeKind::Image(_) => images += 1,
                _ => {}
            });
        }
        assert!(paths >= 2 && images == 0, "the original tile holds {paths} paths and {images} images");

        // The art that was read stays at hand once the file is gone.
        std::fs::remove_file(&linked).unwrap();
        assert_eq!(s.execute("file.saveCopy", &params).unwrap()["warnings"], json!([]));
    }
}

/// The other ways to a native file give the warning too: a save written to a path as it is encoded
/// and a template. The open document keeps its placed object.
#[test]
fn native_saves_to_a_path_and_templates_warn_of_placed_documents_saved_as_previews() {
    let dir = Folder::new("placed-save-path-warns");
    let mut s = reopened_without(&dir, &["one.vectorcraft"]);
    for (command, file) in [("file.saveCopy", "copy.vectorcraft"), ("file.saveAsTemplate", "a.vctemplate"), ("document.save", "own.vectorcraft")] {
        let p = json!({"path": dir.file(file), "version": vectorcraft_format::PLACED_SINCE - 1});
        let r = s.execute(command, &p).unwrap();
        assert_eq!(r["warnings"], json!([PLACED_AS_PREVIEW]), "{command}");
        assert!(s.doc().unwrap().doc.has_placed(), "{command}");
    }
}

/// Two artboards place copies of one file. When one copy is gone, the whole document's file gets the
/// art from the other, and the separate file of the artboard without it holds the preview: the save
/// names that artboard.
#[test]
fn a_save_of_separate_artboards_warns_of_a_placed_document_missing_on_one() {
    let dir = Folder::new("placed-save-artboards");
    let (first, second, parent) = (dir.file("first.vectorcraft"), dir.file("second.vectorcraft"), dir.file("parent.vectorcraft"));
    star_source(&first, "placed-save-artboards");
    write(&second, &std::fs::read(&first).unwrap());
    let mut s = session();
    let on_first = place(&mut s, &first);
    let r = s.execute("file.place", &json!({"path": second, "at": [600, 100]})).unwrap();
    let on_second = NodeId(r["ids"][0].as_u64().unwrap());
    assert_eq!(placed(&s, on_first).key, placed(&s, on_second).key);
    s.execute("artboard.new", &json!({"x": 500, "y": 0, "width": 200, "height": 200})).unwrap();
    save(&mut s, &parent);
    std::fs::remove_file(&first).unwrap();
    open(&mut s, &parent);
    let artboards = &s.doc().unwrap().doc.artboards;
    assert_eq!(artboards.len(), 2);
    let [on_first, on_second] = [0, 1].map(|b| format!("the file of artboard {} “{}”: {PLACED_AS_PREVIEW}", b + 1, artboards[b].name));
    let mut warnings = |separate: bool| {
        let p = json!({"version": vectorcraft_format::PLACED_SINCE - 1, "separateArtboards": separate});
        s.execute("file.saveCopy", &p).unwrap()["warnings"].clone()
    };
    assert_eq!(warnings(false), json!([]), "the other copy gives the art");
    assert_eq!(warnings(true), json!([on_first]));
    std::fs::remove_file(&second).unwrap();
    assert_eq!(warnings(true), json!([PLACED_AS_PREVIEW, on_first, on_second]));
}

/// A placed file found again whose own linked image is missing: a save for an older version keeps that
/// link with its preview, and with Include Linked Files says that the image's file isn't there.
#[test]
fn a_native_save_warns_of_images_missing_in_a_placed_file_only_with_include_linked_files() {
    let dir = Folder::new("placed-save-nested-image");
    let (photo, card, parent) = (dir.file("photo.png"), dir.file("card.vectorcraft"), dir.file("parent.vectorcraft"));
    write(&photo, &crate::tests_links::png(600, 300, RED));
    let mut inner = session();
    crate::tests_links::place(&mut inner, &photo);
    save(&mut inner, &card);
    let mut s = session();
    place(&mut s, &card);
    save(&mut s, &parent);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &parent);
    for (include_linked, want) in [(false, json!([])), (true, json!([IMAGE_AS_PREVIEW]))] {
        let p = json!({"format": "vectorcraft", "version": vectorcraft_format::PLACED_SINCE - 1, "includeLinked": include_linked});
        assert_eq!(s.execute("document.serialize", &p).unwrap()["warnings"], want, "{p}");
    }
}

/// The warning of a save with Include Linked Files for one placed document that links to files.
const LINKS_NOT_INCLUDED: &str =
    "1 placed document links to files that the saved file does not include: where they can't be found, their saved previews show";

/// How many of the warnings of saving the document of `s` with `params` are `warning`.
fn warned(s: &mut Session, params: &Value, warning: &str) -> usize {
    let out = s.execute("document.serialize", params).unwrap();
    out["warnings"].as_array().unwrap().iter().filter(|w| *w == warning).count()
}

/// With Include Linked Files, native, `.ai` and EPS files say that an image linked in a placed file is
/// not in them, also while its file is there.
#[test]
fn a_save_with_linked_files_warns_of_a_placed_file_that_links_to_an_image() {
    let dir = Folder::new("placed-save-nested-link");
    let (photo, card) = (dir.file("photo.png"), dir.file("card.vectorcraft"));
    write(&photo, &crate::tests_links::png(600, 300, RED));
    let mut inner = session();
    crate::tests_links::place(&mut inner, &photo);
    save(&mut inner, &card);
    let mut s = session();
    place(&mut s, &card);
    for (format, option) in [("vectorcraft", "includeLinked"), ("ai", "includeLinked"), ("eps", "includeLinkedFiles")] {
        let [without, with] = [false, true].map(|include| {
            let mut p = json!({"format": format});
            p[option] = json!(include);
            warned(&mut s, &p, LINKS_NOT_INCLUDED)
        });
        assert_eq!([without, with], [0, 1], "{format}");
    }
}

/// Saved with a file for each artboard too, the placed files that link to files are counted once, for the
/// file of the whole document.
#[test]
fn artboard_files_repeat_no_warning_of_links_in_placed_files() {
    let dir = Folder::new("placed-save-nested-link-boards");
    let photo = dir.file("photo.png");
    write(&photo, &crate::tests_links::png(600, 300, RED));
    let mut s = page_session();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 100, "height": 80})).unwrap();
    for (name, x, size) in [("one.vectorcraft", 50, 10), ("two.vectorcraft", 1050, 20)] {
        let card = dir.file(name);
        let mut inner = page_session();
        crate::tests_links::place(&mut inner, &photo);
        // Each file has a mark of its own size.
        inner.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": size, "height": 10})).unwrap();
        save(&mut inner, &card);
        s.execute("file.place", &json!({"path": card, "at": [x, 40]})).unwrap();
    }
    let p = json!({"format": "vectorcraft", "includeLinked": true, "separateArtboards": true});
    let warnings = s.execute("file.saveCopy", &p).unwrap()["warnings"].clone();
    let told: Vec<&str> = warnings.as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("does not include")).collect();
    assert_eq!(told, ["2 placed documents link to files that the saved file does not include: where they can't be found, their saved previews show"]);
}

/// A file linked in a template sublayer of a placed file is not drawn, so its missing file gives no
/// warning in output, and a save with Include Linked Files says that it is not included, both for a sublayer
/// of a group and for one of a layer. A sublayer of a layer that lies off the placed artboard, and a placed
/// file without links, give no warning.
#[test]
fn a_save_with_linked_files_warns_of_a_link_in_a_template_sublayer_of_a_placed_file() {
    use std::sync::Arc;

    let dir = Folder::new("placed-save-template-link");
    let (child, card, plain) = (dir.file("child.vectorcraft"), dir.file("card.vectorcraft"), dir.file("plain.vectorcraft"));
    source(&child, 20.0, 20.0, BLUE, 0);
    source(&plain, 30.0, 20.0, RED, 0);
    let mut inner = session();
    let id = place(&mut inner, &child);
    save(&mut inner, &card);
    std::fs::remove_file(&child).unwrap();
    let mut d = vectorcraft_format::load(&std::fs::read(&card).unwrap()).unwrap();
    let shown = d.remove(id).unwrap();
    let mut notes = Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
        *template = true;
        children.push(shown);
    }
    let green = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), look([0, 255, 0]));
    let art = vec![Arc::new(green), Arc::new(notes)];
    let in_layer = dir.file("in-layer.vectorcraft");
    let mut direct = d.clone();
    Arc::make_mut(&mut direct.layers[0]).children_mut().unwrap().extend(art.iter().cloned());
    write(&in_layer, &vectorcraft_format::save_file(&direct));
    let beside = dir.file("beside.vectorcraft");
    let linked = Arc::make_mut(&mut direct.layers[0]).children_mut().unwrap().last_mut().unwrap();
    let linked = Arc::make_mut(linked).children_mut().unwrap().last_mut().unwrap();
    let NodeKind::PlacedDocument(p) = &mut Arc::make_mut(linked).kind else { panic!("expected a placed document") };
    p.xf = craft_geom::Affine::translate((5000.0, 0.0));
    write(&beside, &vectorcraft_format::save_file(&direct));
    let mut group = Node::group(d.alloc_id(), art);
    group.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group).unwrap();
    write(&card, &vectorcraft_format::save_file(&d));

    let p = json!({"format": "vectorcraft", "includeLinked": true});
    let left_out = json!([LINKS_NOT_INCLUDED]);
    for (file, want) in [(&card, left_out.clone()), (&in_layer, left_out), (&beside, json!([])), (&plain, json!([]))] {
        let mut s = session();
        place(&mut s, file);
        assert_eq!(s.execute("document.serialize", &p).unwrap()["warnings"], want, "{file}");
    }
}

/// An EPS file without its editing data holds no placed document, so it gives no warning of the files
/// that one links to.
#[test]
fn an_eps_file_without_editing_data_does_not_warn_of_links_in_placed_files() {
    let dir = Folder::new("placed-eps-nested-link");
    let (photo, card) = (dir.file("photo.png"), dir.file("card.vectorcraft"));
    write(&photo, &crate::tests_links::png(600, 300, RED));
    let mut inner = session();
    crate::tests_links::place(&mut inner, &photo);
    save(&mut inner, &card);
    let mut s = session();
    place(&mut s, &card);
    let p = json!({"format": "eps", "includeLinkedFiles": true, "previewFormat": "none", "thumbnails": false});
    let without = vectorcraft_format::with_save_node_budget(0, || warned(&mut s, &p, LINKS_NOT_INCLUDED));
    assert_eq!([without, warned(&mut s, &p, LINKS_NOT_INCLUDED)], [0, 1]);
}

/// Two placed files that each place a file that is gone: a save for an older version counts both in one
/// warning.
#[test]
fn a_native_save_counts_the_previews_inside_all_placed_files_in_one_warning() {
    let dir = Folder::new("placed-save-nested-previews");
    let mut s = session();
    for (name, size) in [("one", 20.0), ("two", 30.0)] {
        let (child, card) = (dir.file(&format!("{name}-child.vectorcraft")), dir.file(&format!("{name}.vectorcraft")));
        source(&child, size, 20.0, BLUE, 0);
        let mut inner = session();
        place(&mut inner, &child);
        save(&mut inner, &card);
        std::fs::remove_file(&child).unwrap();
        place(&mut s, &card);
    }
    let p = json!({"format": "vectorcraft", "version": vectorcraft_format::PLACED_SINCE - 1});
    assert_eq!(s.execute("document.serialize", &p).unwrap()["warnings"], json!([TWO_PLACED_AS_PREVIEWS]));
}

/// Places a file of `bytes`, stored whole under `key`, at the top of the first layer of `d`.
fn hold_placed(d: &mut Document, key: String, bytes: &[u8]) {
    use vectorcraft_doc::{ImageBlob, LinkInfo};

    d.images.insert(key.clone(), ImageBlob::new("application/json", bytes.to_vec()));
    let placed = PlacedDocument {
        key,
        link: LinkInfo::new("/missing/placed-inside.vectorcraft"),
        width: 20.0,
        height: 20.0,
        xf: craft_geom::Affine::IDENTITY,
        bounding: false,
        page_box: Default::default(),
        placement: Default::default(),
    };
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    let at = d.layers[0].children().unwrap().len();
    d.insert(Some(layer), at, Node::new(id, NodeKind::PlacedDocument(Box::new(placed)))).unwrap();
}

/// `d` as a file that holds the files placed in it whole, which leaves out their previews.
fn whole_file(d: &Document) -> Vec<u8> {
    let options = vectorcraft_format::SaveOptions { include_linked: true, ..Default::default() };
    vectorcraft_format::save_with(d, &options).unwrap()
}

/// The bytes of a document of one blue square, whose file is gone.
fn leaf_file(dir: &Folder) -> Vec<u8> {
    let leaf = dir.file("leaf.vectorcraft");
    source(&leaf, 20.0, 20.0, BLUE, 0);
    let bytes = std::fs::read(&leaf).unwrap();
    std::fs::remove_file(&leaf).unwrap();
    bytes
}

/// Writes to `path` a document that is placed with documents nested in it to one level more than drawing
/// reads. Each has a red square of its own.
fn too_deep_source(dir: &Folder, path: &str) {
    use vectorcraft_doc::placed_document::MAX_DEPTH;

    let mut bytes = leaf_file(dir);
    for level in 0..MAX_DEPTH {
        let mut d = Document::new(20.0, 20.0);
        let (id, layer) = (d.alloc_id(), d.layers[0].id);
        d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look(RED))).unwrap();
        hold_placed(&mut d, format!("too-deep-{level}"), &bytes);
        bytes = whole_file(&d);
    }
    write(path, &bytes);
}

/// The warning of output that leaves out one placed document because of the limits of drawing.
const PAST_LIMIT: &str =
    "1 placed document output as its preview: the source search reached its read limit. A document without a preview is left out";

/// A document nested one level deeper than drawing reads shows nothing without a preview. A save for an
/// older version, vector exports and output drawn in pixels all say so. A save that holds the placed file
/// itself says that it did not look for links in all of the documents.
#[test]
fn output_warns_of_a_document_nested_too_deep_inside_a_placed_file() {
    let dir = Folder::new("placed-too-deep");
    let deep = dir.file("deep.vectorcraft");
    too_deep_source(&dir, &deep);
    let mut s = session();
    place(&mut s, &deep);
    let older = vectorcraft_format::PLACED_SINCE - 1;
    for (params, want) in [
        (json!({"format": "vectorcraft", "version": older, "preview": false, "pdfCompatible": false}), 1),
        (json!({"format": "pdf", "preserveEditing": false}), 1),
        (json!({"format": "svg", "images": "embed"}), 1),
        (json!({"format": "png", "ppi": 72}), 1),
        (json!({"format": "vectorcraft", "includeLinked": true, "preview": false, "pdfCompatible": false}), 0),
    ] {
        assert_eq!(warned(&mut s, &params, PAST_LIMIT), want, "{params}");
    }
    let included = json!({"format": "vectorcraft", "includeLinked": true, "preview": false, "pdfCompatible": false});
    let warnings = s.execute("document.serialize", &included).unwrap()["warnings"].to_string();
    assert!(warnings.contains("1 placed document may link to files"), "{warnings}");
}

/// An SVG with linked images counts a document nested too deep once when the file that holds it is placed
/// twice, drawn as an image by an effect and as vectors.
#[test]
fn an_svg_counts_a_document_nested_too_deep_in_an_effect_image_once() {
    let dir = Folder::new("placed-too-deep-effect");
    let deep = dir.file("deep.vectorcraft");
    too_deep_source(&dir, &deep);
    let mut s = session();
    let id = place(&mut s, &deep);
    radial_blur(&mut s, id);
    place(&mut s, &deep);
    assert_eq!(warned(&mut s, &json!({"format": "svg", "images": "link"}), PAST_LIMIT), 1);
}

/// The warning of output about one placed document whose file the document does not hold.
const WITHOUT_FILE: &str = "1 placed document shows nothing: neither its file nor a preview of it is in the document (relink it)";

/// A document with a red square and, over it, a placed document whose file it does not hold.
fn with_a_lost_placement() -> (Session, NodeId) {
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    hold_placed(d, "lost-placement".into(), &[]);
    d.images.remove("lost-placement").unwrap();
    let mut lost = None;
    d.visit_placed(|n, _| lost = Some(n.id));
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look(RED))).unwrap();
    (s, lost.unwrap())
}

/// A placed document whose file is not in the document shows nothing, and exports, a save for an older
/// version and a print job say so. A PDF does not count one that is hidden.
#[test]
fn output_warns_of_a_placed_document_whose_file_is_not_in_the_document() {
    let (mut s, lost) = with_a_lost_placement();
    let older = vectorcraft_format::PLACED_SINCE - 1;
    let pdf = json!({"format": "pdf", "preserveEditing": false});
    for params in [
        json!({"format": "vectorcraft", "version": older, "preview": false, "pdfCompatible": false}),
        pdf.clone(),
        json!({"format": "eps"}),
        json!({"format": "svg", "images": "embed"}),
        json!({"format": "svg", "images": "link"}),
        json!({"format": "png", "ppi": 72}),
        json!({"format": "hpgl"}),
        json!({"format": "cmx"}),
        json!({"format": "dxf"}),
    ] {
        assert_eq!(warned(&mut s, &params, WITHOUT_FILE), 1, "{params}");
    }
    let printed = s.execute("file.print", &json!({"format": "pdf"})).unwrap();
    assert_eq!(printed["warnings"].as_array().unwrap().iter().filter(|w| *w == WITHOUT_FILE).count(), 1, "{}", printed["warnings"]);

    let state = s.doc_mut().unwrap();
    Arc::make_mut(&mut state.doc).node_mut(lost).unwrap().visible = false;
    state.revision += 1;
    assert_eq!(warned(&mut s, &pdf, WITHOUT_FILE), 0, "hidden");
}

/// A file that leaves opacity masks out does not count a placed document without its file that only such a
/// mask shows. One that holds the mask does.
#[test]
fn a_placed_document_without_its_file_in_a_mask_counts_where_the_mask_is_written() {
    let (mut s, _) = with_a_lost_placement_in_a_mask();
    for (params, want) in [
        (json!({"format": "svg", "images": "link"}), 1),
        (json!({"format": "svg", "images": "link", "profile": "tiny12"}), 0),
        (json!({"format": "svg", "images": "embed", "profile": "tiny12"}), 0),
        (json!({"format": "hpgl"}), 0),
        (json!({"format": "dxf"}), 0),
        (json!({"format": "emf"}), 0),
    ] {
        assert_eq!(warned(&mut s, &params, WITHOUT_FILE), want, "{params}");
    }
}

/// An EMF draws a group with a drop shadow into an image, which shows the opacity masks in the group. A plot
/// holds no images, so it leaves out those masks.
#[test]
fn a_placed_document_without_its_file_in_a_mask_counts_where_an_effect_image_shows_it() {
    let (mut s, square) = with_a_lost_placement_in_a_mask();
    let group = s.execute("object.group", &json!({"ids": [square.0]})).unwrap()["id"].clone();
    let params = json!({"x": 5, "y": 5, "blur": 3});
    s.execute("effect.apply", &json!({"ids": [group], "item": null, "effect": "stylize.dropShadow", "params": params})).unwrap();
    for (format, want) in [("emf", 1), ("hpgl", 0)] {
        let params = json!({"format": format});
        assert_eq!(warned(&mut s, &params, WITHOUT_FILE), want, "{params}");
    }
}

/// [`with_a_lost_placement`] in the opacity mask of the red square, whose id it gives.
fn with_a_lost_placement_in_a_mask() -> (Session, NodeId) {
    let (mut s, lost) = with_a_lost_placement();
    let square = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    let state = s.doc_mut().unwrap();
    let d = Arc::make_mut(&mut state.doc);
    let placed = d.remove(lost).unwrap();
    let white = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look([255; 3]));
    let mask = Node::group(d.alloc_id(), vec![Arc::new(white), placed]);
    d.node_mut(square).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    state.revision += 1;
    (s, square)
}

/// A plot leaves out the layers that do not print, so a placed document without its file on one does not
/// count. Files that hold those layers count it.
#[test]
fn vector_exports_count_a_missing_placement_on_a_non_printing_layer_only_when_written() {
    let (mut s, lost) = with_a_lost_placement();
    let state = s.doc_mut().unwrap();
    let d = Arc::make_mut(&mut state.doc);
    let placed = d.remove(lost).unwrap();
    let mut layer = Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, printable, .. } = &mut layer.kind {
        children.push(placed);
        *printable = false;
    }
    d.layers.push(Arc::new(layer));
    state.revision += 1;
    for (format, want) in [("hpgl", 0), ("dxf", 1), ("png", 1)] {
        let params = json!({"format": format});
        assert_eq!(warned(&mut s, &params, WITHOUT_FILE), want, "{params}");
    }
}

/// A PDF leaves the layers that do not print out of symbols too, unless `includeNonPrinting` or `createLayers`
/// keeps them. A placed document without its file on such a layer then counts only when the PDF draws the
/// symbol into an image, which shows the layer.
#[test]
fn a_pdf_counts_a_missing_placement_on_a_non_printing_layer_of_a_symbol_only_when_written() {
    let (mut s, lost) = with_a_lost_placement();
    let state = s.doc_mut().unwrap();
    let d = Arc::make_mut(&mut state.doc);
    let placed = d.remove(lost).unwrap();
    let mut notes = Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, printable, .. } = &mut notes.kind {
        children.push(placed);
        *printable = false;
    }
    let red = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look(RED));
    let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(red), Arc::new(notes)]));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mixed".into(), art });
    let (instance, layer) = (d.alloc_id(), d.layers[0].id);
    let kind = NodeKind::SymbolInstance { symbol: "Mixed".into(), xf: Default::default() };
    d.insert(Some(layer), 0, Node::new(instance, kind)).unwrap();
    state.revision += 1;
    let pdf = |include: bool, layers: bool| json!({"format": "pdf", "preserveEditing": false, "includeNonPrinting": include, "createLayers": layers});
    for (include, layers, want) in [(false, false, 0), (true, false, 1), (false, true, 1)] {
        let params = pdf(include, layers);
        assert_eq!(warned(&mut s, &params, WITHOUT_FILE), want, "{params}");
    }
    let params = json!({"amount": 4, "quality": "draft"});
    s.execute("effect.apply", &json!({"ids": [instance.0], "item": null, "effect": "blur.radial", "params": params})).unwrap();
    assert_eq!(warned(&mut s, &pdf(false, false), WITHOUT_FILE), 1, "in an image");
}

/// A WMF writes one color for a pattern, so a placed document without its file in the tile does not count.
#[test]
fn vector_exports_count_a_missing_placement_in_a_pattern_only_when_written() {
    let (mut s, lost) = with_a_lost_placement();
    let state = s.doc_mut().unwrap();
    let d = Arc::make_mut(&mut state.doc);
    let placed = d.remove(lost).unwrap();
    let holder = d.layers[0].children().unwrap()[0].clone();
    let tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    let red = Node::path(d.alloc_id(), shapes::rectangle(tile), look(RED));
    let mut pattern = vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(red), placed]);
    pattern.tile = tile;
    d.patterns.push(pattern);
    let paint = Paint::Pattern { pattern: "Tile".into(), xf: Default::default() };
    d.node_mut(holder.id).unwrap().appearance = Appearance::basic(paint, Paint::None, 0.0).into();
    state.revision += 1;
    for (format, want) in [("wmf", 0), ("emf", 1), ("png", 1)] {
        let params = json!({"format": format});
        assert_eq!(warned(&mut s, &params, WITHOUT_FILE), want, "{params}");
    }
}

/// SVG Tiny 1.2 leaves out the opacity masks in placed files too. A placed document without its file in one
/// counts when an effect or a halftone around the masked object shows the mask.
#[test]
fn embedded_svg_tiny_counts_masks_in_placed_files_only_when_sampled() {
    for effect in [None, Some(("blur.radial", json!({"amount": 4, "quality": "draft"}))), Some(("addon.color.halftone", json!({"frequency": 20})))] {
        let (mut inner, square) = with_a_lost_placement_in_a_mask();
        if let Some((id, params)) = &effect {
            let d = Arc::make_mut(&mut inner.doc_mut().unwrap().doc);
            let art = d.remove(square).unwrap();
            let group = d.alloc_id();
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, Node::group(group, vec![art])).unwrap();
            inner.execute("effect.apply", &json!({"ids": [group.0], "item": null, "effect": id, "params": params})).unwrap();
        }
        let bytes = whole_file(&inner.doc().unwrap().doc);
        let mut outer = session();
        let d = Arc::make_mut(&mut outer.doc_mut().unwrap().doc);
        hold_placed(d, "masked-file".into(), &bytes);
        let svg = json!({"format": "svg", "images": "embed"});
        let tiny = json!({"format": "svg", "images": "embed", "profile": "tiny12"});
        assert_eq!(warned(&mut outer, &svg, WITHOUT_FILE), 1, "{effect:?}");
        assert_eq!(warned(&mut outer, &tiny, WITHOUT_FILE), usize::from(effect.is_some()), "{effect:?}");
    }
}

/// An SVG with linked images counts a placed document without its file once when an effect draws it into an
/// image and the art shows it as well.
#[test]
fn an_svg_counts_a_placed_document_without_its_file_in_an_effect_image_once() {
    let (mut s, lost) = with_a_lost_placement();
    let square = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    let group = s.execute("object.group", &json!({"ids": [square.0, lost.0]})).unwrap()["id"].as_u64().unwrap();
    radial_blur(&mut s, NodeId(group));
    let link = json!({"format": "svg", "images": "link"});
    assert_eq!(warned(&mut s, &link, WITHOUT_FILE), 1, "in the image");
    let state = s.doc_mut().unwrap();
    let d = Arc::make_mut(&mut state.doc);
    let again = Node { id: d.alloc_id(), ..d.node(lost).unwrap().clone() };
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, again).unwrap();
    state.revision += 1;
    assert_eq!(warned(&mut s, &link, WITHOUT_FILE), 1, "in the image and as art");
}

/// A save with Include Linked Files looks for links in every file placed in the document, however many
/// there are.
#[test]
fn a_save_with_linked_files_counts_every_placed_file_that_links_to_an_image() {
    use vectorcraft_doc::placed_document::MAX_PLACED_READS;

    let dir = Folder::new("placed-save-many-links");
    let (photo, card) = (dir.file("photo.png"), dir.file("card.vectorcraft"));
    write(&photo, &crate::tests_links::png(600, 300, RED));
    let mut inner = page_session();
    crate::tests_links::place(&mut inner, &photo);
    save(&mut inner, &card);
    let bytes = std::fs::read(&card).unwrap();
    let mut s = page_session();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let count = MAX_PLACED_READS + 1;
    for i in 0..count {
        hold_placed(doc, format!("many-links-{i}"), &bytes);
    }
    let p = json!({"format": "vectorcraft", "includeLinked": true, "preview": false, "pdfCompatible": false});
    let warnings = s.execute("document.serialize", &p).unwrap()["warnings"].clone();
    let told: Vec<&str> = warnings.as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("does not include")).collect();
    assert_eq!(told.len(), 1, "{warnings}");
    assert!(told[0].starts_with(&format!("{count} placed documents link to files")), "{warnings}");
}

/// The file of the whole document reads the most nested documents it can inside the placed file on the first
/// artboard, so it does not look through the one on the second. The file of the second artboard does, and
/// its warning of the link in there is given with the artboard's name, also when the whole document has
/// another placed file with a link.
#[test]
fn an_artboard_file_warns_of_a_link_that_the_whole_file_did_not_look_for() {
    use vectorcraft_doc::placed_document::MAX_PLACED_READS;

    let dir = Folder::new("placed-save-unlooked-link-boards");
    let (photo, card) = (dir.file("photo.png"), dir.file("card.vectorcraft"));
    write(&photo, &crate::tests_links::png(600, 300, RED));
    let mut inner = page_session();
    crate::tests_links::place(&mut inner, &photo);
    save(&mut inner, &card);
    let linking = std::fs::read(&card).unwrap();
    let leaf = leaf_file(&dir);
    let mut crowd = Document::new(100.0, 50.0);
    for i in 0..MAX_PLACED_READS {
        hold_placed(&mut crowd, format!("unlooked-leaf-{i}"), &leaf);
    }
    let mut outer = Document::new(100.0, 50.0);
    hold_placed(&mut outer, "unlooked-card".into(), &linking);
    let (crowd, outer) = (whole_file(&crowd), whole_file(&outer));

    for another in [false, true] {
        let mut s = page_session();
        s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 100, "height": 80, "name": "Second"})).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        // The keys are looked through in their order.
        hold_placed(doc, "unlooked-a".into(), &crowd);
        hold_placed(doc, "unlooked-b".into(), &outer);
        let moved = std::sync::Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().last_mut().unwrap();
        let NodeKind::PlacedDocument(p) = &mut std::sync::Arc::make_mut(moved).kind else { panic!("expected a placed document") };
        p.xf = craft_geom::Affine::translate((1010.0, 10.0));
        if another {
            hold_placed(doc, "unlooked-c".into(), &linking);
        }
        let p = json!({"format": "vectorcraft", "includeLinked": true, "separateArtboards": true, "preview": false, "pdfCompatible": false});
        let warnings = s.execute("file.saveCopy", &p).unwrap()["warnings"].clone();
        let told: Vec<&str> = warnings.as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("does not include")).collect();
        let whole = told.iter().filter(|w| w.starts_with("1 placed document may link to files")).count();
        let second = told.iter().filter(|w| w.contains("Second") && w.contains("1 placed document links to files")).count();
        assert_eq!((whole, second), (1, 1), "another file with a link: {another}, {warnings}");
    }
}

/// A save with Include Linked Files says that it could not look for links in a placed document whose
/// stored file cannot be opened.
#[test]
fn a_save_with_linked_files_warns_of_a_placed_file_that_cannot_be_opened() {
    let mut s = page_session();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    hold_placed(doc, "links-unreadable".into(), b"not a document");
    let p = json!({"format": "vectorcraft", "includeLinked": true, "preview": false, "pdfCompatible": false});
    let warnings = s.execute("document.serialize", &p).unwrap()["warnings"].to_string();
    assert!(warnings.contains("1 placed document may link to files"), "{warnings}");
}

/// A placed file that holds one more placed document than drawing reads: a save for an older version
/// and vector exports, which lack the art of one, say so. A save that holds the placed file itself and
/// an export drawn in pixels do not. That save says that it did not look for links in all of them.
#[test]
fn output_warns_of_documents_past_the_read_limit_inside_a_placed_file() {
    use vectorcraft_doc::placed_document::MAX_PLACED_READS;

    let dir = Folder::new("placed-past-read-limit");
    let crowd = dir.file("crowd.vectorcraft");
    let bytes = leaf_file(&dir);
    let mut d = Document::new(100.0, 50.0);
    for i in 0..=MAX_PLACED_READS {
        hold_placed(&mut d, format!("past-limit-leaf-{i}"), &bytes);
    }
    write(&crowd, &whole_file(&d));

    let mut s = session();
    place(&mut s, &crowd);
    let included = json!({"format": "vectorcraft", "includeLinked": true, "preview": false, "pdfCompatible": false});
    let warnings = s.execute("document.serialize", &included).unwrap()["warnings"].to_string();
    assert!(warnings.contains("1 placed document may link to files"), "{warnings}");
    let older = vectorcraft_format::PLACED_SINCE - 1;
    for (params, want) in [
        (json!({"format": "vectorcraft", "version": older, "preview": false, "pdfCompatible": false}), 1),
        (json!({"format": "pdf", "preserveEditing": false}), 1),
        (json!({"format": "svg", "images": "embed"}), 1),
        (json!({"format": "svg", "images": "link"}), 1),
        // Output drawn in pixels reads them all.
        (json!({"format": "png", "ppi": 72}), 0),
        (json!({"format": "vectorcraft", "includeLinked": true, "preview": false, "pdfCompatible": false}), 0),
    ] {
        assert_eq!(warned(&mut s, &params, PAST_LIMIT), want, "{params}");
    }
}

/// A `.ai` file warns once of a placed document whose file is missing when its pages or its editing
/// copy show the preview, and with Include Linked Files also when it holds only the native document.
#[test]
fn an_ai_file_warns_once_of_a_placed_document_whose_file_is_missing() {
    let dir = Folder::new("placed-ai-warns-once");
    let mut s = reopened_without(&dir, &["one.vectorcraft"]);
    for (pdf_compatible, editing_data, include_linked, want) in [
        (true, true, true, 1),
        (true, false, true, 1),
        (true, false, false, 1),
        (false, true, true, 1),
        (false, true, false, 1),
        (false, false, true, 1),
        (false, false, false, 0),
    ] {
        let p = json!({"format": "ai", "pdfCompatible": pdf_compatible, "editingData": editing_data, "includeLinked": include_linked});
        let out = s.execute("document.serialize", &p).unwrap();
        let warned = out["warnings"].as_array().unwrap().iter().filter(|w| **w == PLACED_AS_PREVIEW).count();
        assert_eq!(warned, want, "{p}: {}", out["warnings"]);
    }
}

/// A `.ai` file counts the missing linked images of all placed documents in one warning.
#[test]
fn an_ai_file_counts_the_missing_linked_images_of_all_placed_documents_once() {
    let dir = Folder::new("placed-ai-two-missing-images");
    let wide = dir.file("missing-ai-wide.png");
    let tall = dir.file("missing-ai-tall.png");
    let parent = dir.file("missing-ai-image-parent.vectorcraft");
    let mut s = session();
    for (photo, name, width, height, color) in
        [(&wide, "missing-ai-wide.vectorcraft", 600, 300, RED), (&tall, "missing-ai-tall.vectorcraft", 300, 700, BLUE)]
    {
        let card = dir.file(name);
        write(photo, &crate::tests_links::png(width, height, color));
        let mut inner = session();
        crate::tests_links::place(&mut inner, photo);
        save(&mut inner, &card);
        place(&mut s, &card);
    }
    save(&mut s, &parent);
    std::fs::remove_file(&wide).unwrap();
    std::fs::remove_file(&tall).unwrap();
    open(&mut s, &parent);
    for pdf_compatible in [false, true] {
        let p = json!({"format": "ai", "pdfCompatible": pdf_compatible, "editingData": false, "includeLinked": true});
        let out = s.execute("document.serialize", &p).unwrap();
        let warnings = out["warnings"].as_array().unwrap().iter().filter_map(Value::as_str);
        let counted: Vec<&str> = warnings.filter(|w| w.contains("linked image")).filter_map(|w| w.split(" output as").next()).collect();
        assert_eq!(counted, ["2 linked images"], "{p}: {}", out["warnings"]);
    }
}

/// Output warns about a missing file that a placed file links in an ordinary sublayer of a group with
/// a fill, and not about one linked in a template sublayer there, which it does not draw.
#[test]
fn output_does_not_look_for_files_linked_in_template_sublayers() {
    use std::sync::Arc;

    let dir = Folder::new("placed-template-missing");
    for template in [false, true] {
        let (child, card) = (dir.file("child.vectorcraft"), dir.file("card.vectorcraft"));
        source(&child, 20.0, 20.0, BLUE, 0);
        let mut s = session();
        let id = place(&mut s, &child);
        save(&mut s, &card);
        std::fs::remove_file(&child).unwrap();
        // The placed child goes in a sublayer of a group with a fill, beside a green square.
        let mut d = vectorcraft_format::load(&std::fs::read(&card).unwrap()).unwrap();
        let shown = d.remove(id).unwrap();
        let mut notes = Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(1));
        if let NodeKind::Layer { children, template: is_template, .. } = &mut notes.kind {
            *is_template = template;
            children.push(shown);
        }
        let green = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), look([0, 255, 0]));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(green), Arc::new(notes)]);
        group.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        write(&card, &vectorcraft_format::save_file(&d));

        let mut s = session();
        place(&mut s, &card);
        let warnings = s.execute("document.serialize", &json!({"format": "pdf"})).unwrap()["warnings"].to_string();
        assert_eq!(warnings.contains("placed document output as its preview"), !template, "template {template}: {warnings}");
    }
}

/// The preview of a `.ai` page to place, read from the file's editing data, draws no template
/// sublayers that a group with an effect would read, as its frame is measured without them.
#[test]
fn the_preview_of_a_page_to_place_leaves_out_template_sublayers() {
    let dir = Folder::new("placed-template-page-preview");
    let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|sublayer| {
        let src = dir.file("card.vectorcraft");
        dressed_group_source(&src, "distort.transform", sublayer);
        let mut s = session();
        open(&mut s, &src);
        let ai = decode(&s.execute("document.save", &json!({"format": "ai", "options": {"pdfCompatible": false}})).unwrap());
        let options = crate::cmd::fileio::LoadOptions { crop: vectorcraft_pdf::CropTo::Bounding, ..Default::default() };
        let d = crate::cmd::place::pdf_preview_document("card.ai", &ai, None, 0, &options).expect("a preview");
        let symbol = &d.symbols.iter().find(|s| s.name == "Dressed").expect("the symbol").art;
        ([d.layers.iter().map(|l| notes_in(l)).sum::<usize>(), notes_in(symbol)], d.artboards[0].rect)
    });
    assert_eq!((art.0, template.0, empty.0), ([1; 2], [0; 2], [0; 2]), "the art and symbol");
    assert_eq!(template.1, empty.1, "the frame");
    assert_ne!(art.1, empty.1, "an ordinary sublayer counts in the frame");
}

/// An SVG that carries its document is placed centered by the bounds of its art, which leave out
/// the template sublayers that an effect of a symbol or a group would read.
#[test]
fn an_svg_is_placed_by_its_art_without_template_sublayers() {
    let dir = Folder::new("placed-template-svg");
    for (kind, source) in [("symbol", dressed_symbol_source as fn(&str, &str, Sublayer)), ("group", dressed_group_source)] {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|sublayer| {
            let (src, svg) = (dir.file("card.vectorcraft"), dir.file("card.svg"));
            source(&src, "distort.transform", sublayer);
            let mut s = session();
            open(&mut s, &src);
            let out = s.execute("document.serialize", &json!({"format": "svg", "preserveEditing": true})).unwrap();
            write(&svg, out["text"].as_str().unwrap().as_bytes());
            let mut s = session();
            let r = s.execute("file.place", &json!({"path": svg, "at": [200, 150]})).unwrap();
            let doc = &s.doc().unwrap().doc;
            // Where the first path or symbol instance lands.
            let mut at = None;
            doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().walk(&mut |n| {
                at = at.or(match &n.kind {
                    NodeKind::Path { .. } => n.geometric_bounds().map(|b| b.origin()),
                    NodeKind::SymbolInstance { xf, .. } => Some(xf.translation().to_point()),
                    _ => None,
                });
            });
            at.expect("the art")
        });
        assert_eq!(template, empty, "{kind}: a template sublayer is left out");
        assert_ne!(art, empty, "{kind}: an ordinary sublayer counts");
    }
}

/// Batch centers a file it places in the open document by the bounds of its art, which leave out the
/// template sublayers that an effect of a symbol or a group would read.
#[test]
fn a_batch_places_files_by_their_art_without_template_sublayers() {
    for (kind, source) in [("symbol", dressed_symbol_source as fn(&str, &str, Sublayer)), ("group", dressed_group_source)] {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|sublayer| {
            let dir = vectorcraft_testkit::TempDir::new("batch-template-bounds");
            source(&dir.join("card.vectorcraft").to_string_lossy(), "distort.transform", sublayer);
            let mut s = session();
            let commands = json!([{"command": "object.unlockAll"}]);
            let r = s.execute("action.batch", &json!({"folder": dir.to_string_lossy(), "placeInSameDocument": true, "commands": commands})).unwrap();
            assert_eq!((&r["count"], &r["failed"]), (&json!(1), &json!(0)), "{r}");
            let doc = &s.doc().unwrap().doc;
            // Where the first path or symbol instance lands.
            let mut at = None;
            doc.node(NodeId(r["processed"][0]["placed"].as_u64().unwrap())).unwrap().walk(&mut |n| {
                at = at.or(match &n.kind {
                    NodeKind::Path { .. } => n.geometric_bounds().map(|b| b.origin()),
                    NodeKind::SymbolInstance { xf, .. } => Some(xf.translation().to_point()),
                    _ => None,
                });
            });
            at.expect("the art")
        });
        assert_eq!(template, empty, "{kind}: a template sublayer is left out");
        assert_ne!(art, empty, "{kind}: an ordinary sublayer counts");
    }
}

#[test]
fn a_placed_document_is_vectors_in_every_output() {
    let dir = Folder::new("placed-outputs");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    place(&mut s, &src);
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    let text = svg["text"].as_str().unwrap();
    assert!(!text.contains("<image") && (text.contains("<path") || text.contains("<rect")), "drawn as paths: {text}");
    let (images, paths) = pdf_contents(&decode(&s.execute("document.serialize", &json!({"format": "pdf"})).unwrap()));
    assert_eq!(images, 0, "no image in the PDF");
    assert!(paths > 0);
    let png = decode(&s.execute("document.serialize", &json!({"format": "png"})).unwrap());
    let [r, g, b, _] = craft_image_codecs::decode(&png)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8()
        .get_pixel(200, 150)
        .0;
    assert!(near([r, g, b], RED), "{:?}", [r, g, b]);
    for format in ["eps", "emf", "dxf"] {
        let out = s.execute("document.serialize", &json!({"format": format})).unwrap();
        assert!(out.to_string().len() > 200, "{format}: {out}");
    }
    let info = s.execute("document.info", &json!({})).unwrap();
    assert!(info.to_string().contains("\"placedDocuments\""), "{info}");
}

/// A DXF writes a hidden layer in a symbol, switched off, so its warnings count a linked image there of
/// which only the preview is left.
#[test]
fn a_dxf_counts_the_preview_on_a_hidden_layer_in_a_symbol() {
    let dir = Folder::new("symbol-dxf-hidden-layer");
    let photo = dir.file("photo.png");
    write(&photo, &crate::tests_links::png(600, 300, RED));
    let mut s = session();
    let image = crate::tests_links::place(&mut s, &photo);
    let saved = dir.file("art.vectorcraft");
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    s.edit("Move the image to a layer in a symbol", |d, _| {
        let mut layer = Node::layer(d.alloc_id(), "Photo", vectorcraft_doc::LayerColor::Preset(1));
        *layer.children_mut().unwrap() = vec![d.remove(image)?];
        let art = Node::group(d.alloc_id(), vec![std::sync::Arc::new(layer)]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: std::sync::Arc::new(art) });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: craft_geom::Affine::IDENTITY });
        d.insert(d.default_layer(), usize::MAX, instance)?;
        Ok(())
    })
    .unwrap();
    for visible in [true, false] {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let card = doc.symbols.iter_mut().find(|symbol| symbol.name == "Card").unwrap();
        let layers = std::sync::Arc::make_mut(&mut card.art).children_mut().unwrap();
        std::sync::Arc::make_mut(&mut layers[0]).visible = visible;
        let out = s.execute("document.serialize", &json!({"format": "dxf"})).unwrap();
        assert_eq!(out["linked"].as_array().map(Vec::len), Some(1), "visible layer: {visible}");
        let warnings = out["warnings"].to_string();
        assert!(warnings.contains("1 linked image output as its preview"), "visible layer: {visible}: {warnings}");
    }
}

/// A placed file shows its art without its hidden layers, so a DXF neither writes a linked image there
/// nor counts its preview.
#[test]
fn a_dxf_leaves_out_the_hidden_layers_of_a_placed_file() {
    let dir = Folder::new("placed-dxf-hidden-layer");
    let photo = dir.file("photo.png");
    for visible in [true, false] {
        write(&photo, &crate::tests_links::png(600, 300, RED));
        let card = dir.file(&format!("card-{visible}.vectorcraft"));
        let mut child = session();
        crate::tests_links::place(&mut child, &photo);
        let doc = std::sync::Arc::make_mut(&mut child.doc_mut().unwrap().doc);
        std::sync::Arc::make_mut(&mut doc.layers[0]).visible = visible;
        let mut shown = Node::layer(doc.alloc_id(), "Shown", vectorcraft_doc::LayerColor::Preset(1));
        let square = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look(BLUE));
        *shown.children_mut().unwrap() = vec![std::sync::Arc::new(square)];
        doc.layers.push(std::sync::Arc::new(shown));
        save(&mut child, &card);
        std::fs::remove_file(&photo).unwrap();

        let mut s = session();
        place(&mut s, &card);
        let out = s.execute("document.serialize", &json!({"format": "dxf"})).unwrap();
        assert_eq!(out["linked"].as_array().map(Vec::len), visible.then_some(1), "visible layer: {visible}");
        let warnings = out["warnings"].to_string();
        assert_eq!(warnings.contains("linked image output as its preview"), visible, "visible layer: {visible}: {warnings}");
    }
}

#[test]
fn a_placed_documents_spot_color_stays_a_spot_color_in_a_cmx_file() {
    let dir = Folder::new("placed-cmx-spot");
    let src = dir.file("logo.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    d.swatches.push(vectorcraft_color::Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let paint = Paint::Solid { color: gold, swatch: Some("Gold".into()), tint: 1.0 };
    let look = Appearance::basic(paint, Paint::None, 0.0);
    d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look)).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    let mut s = session();
    place(&mut s, &src);
    assert!(s.doc().unwrap().doc.swatch("Gold").is_none(), "the placing document has no swatch of that name");
    let bytes = decode(&s.execute("document.serialize", &json!({"format": "cmx"})).unwrap());
    let drawing = craft_cdr::read_cmx(&bytes, craft_cdr::Limits::default()).unwrap();
    let mut fills = Vec::new();
    for o in drawing.pages.iter().flat_map(|p| &p.layers).flat_map(|l| &l.objects) {
        if let craft_cdr::model::Object::Shape(shape) = o {
            fills.extend(shape.fill.clone());
        }
    }
    assert!(fills.iter().any(|c| matches!(c, craft_cdr::model::Color::Spot { name, .. } if name == "Gold")), "{fills:?}");
}

/// Writes a file `title` at `path` that is filled with the spot ink `Label Red`.
fn label_source(path: &str, title: &str) {
    let mut d = Document::new(100.0, 50.0);
    d.title = title.into();
    let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    d.swatches.push(vectorcraft_color::Swatch { name: "Label Red".into(), paint: Paint::solid(red), global: true, spot: true });
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let paint = Paint::Solid { color: red, swatch: Some("Label Red".into()), tint: 1.0 };
    let look = Appearance::basic(paint, Paint::None, 0.0);
    d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look)).unwrap();
    write(path, &vectorcraft_format::save_file(&d));
}

/// The names of the plates in a `color.plates` or `view.separationsPreview` reply.
fn plate_names(r: &Value) -> Vec<&str> {
    r["plates"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect()
}

/// `readFiles: false` lists the inks of the files read already, reads none and refuses a plate it does
/// not know; the command without it reads the file. An ink found that way shows while every plate does.
#[test]
fn separations_preview_reads_no_placed_file_with_read_files_false() {
    let _global = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _view = crate::tests_colormgmt::DefaultView::new();
    let dir = Folder::new("placed-preview-unread");
    let (src, saved) = (dir.file("label.vectorcraft"), dir.file("parent.vectorcraft"));
    label_source(&src, "placed-preview-unread");
    let mut s = session();
    let id = place(&mut s, &src);
    save(&mut s, &saved);
    // The file is away while the document opens, so nothing has read it.
    let bytes = std::fs::read(&src).unwrap();
    std::fs::remove_file(&src).unwrap();
    open(&mut s, &saved);
    let key = placed(&s, id).key;
    assert!(s.doc().unwrap().doc.images[&key].is_proxy());
    write(&src, &bytes);

    let process = ["Cyan", "Magenta", "Yellow", "Black"];
    let mut run = |p: Value| s.execute("view.separationsPreview", &p);
    let r = run(json!({"on": true, "readFiles": false})).unwrap();
    assert_eq!(plate_names(&r), process);
    assert_eq!((&r["incomplete"], &r["allPlates"]), (&json!(true), &json!(true)), "{r}");
    let err = run(json!({"only": "Label Red", "readFiles": false})).unwrap_err().to_string();
    assert!(err.contains("unknown plate `Label Red` (a placed file has not been read, and `readFiles` is false)"), "{err}");
    let r = run(json!({"colorSinglePlate": false, "readFiles": false})).unwrap();
    assert_eq!(plate_names(&r), process, "neither command read the file");

    let r = run(json!({"on": true})).unwrap();
    assert_eq!(plate_names(&r), ["Cyan", "Magenta", "Yellow", "Black", "Label Red"]);
    assert_eq!(r.get("incomplete"), None, "{r}");
    assert_eq!(r["plates"][4]["visible"], true, "every plate shows, the one found now included");
    let r = run(json!({"toggle": "Label Red", "readFiles": false})).unwrap();
    assert_eq!(r["plates"][4]["visible"], false, "the plate of a file read already is known: {r}");
}

/// Separations Preview lists a spot ink that only a placed file has, shows it on its own plate and
/// samples it there.
#[test]
fn separations_preview_lists_a_spot_ink_only_a_placed_file_has() {
    let _global = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let _view = crate::tests_colormgmt::DefaultView::new();
    let dir = Folder::new("placed-preview-spot");
    let src = dir.file("label.vectorcraft");
    label_source(&src, "placed-preview-spot");
    let mut s = session();
    place(&mut s, &src);
    assert!(s.doc().unwrap().doc.swatch("Label Red").is_none(), "the placing document has no swatch of that name");

    let names = |r: &Value| -> Vec<String> { plate_names(r).into_iter().map(str::to_string).collect() };
    let all = ["Cyan", "Magenta", "Yellow", "Black", "Label Red"];
    assert_eq!(names(&s.execute("color.plates", &json!({})).unwrap()), all);
    s.execute("view.separationsPreview", &json!({"on": true})).unwrap();
    assert_eq!(vectorcraft_render::proof::view().separations.unwrap(), all, "every plate shows");
    s.execute("view.separationsPreview", &json!({"only": "Label Red"})).unwrap();
    assert_eq!(vectorcraft_render::proof::view().separations.unwrap(), ["Label Red"]);
    let mut percent = |plate: &str| {
        let r = s.execute("color.samplePlate", &json!({"x": 200, "y": 150, "plate": plate})).unwrap();
        r["percent"].as_f64().unwrap()
    };
    assert!(percent("Label Red") > 95.0, "solid ink on its own plate");
    assert!(percent("Magenta") < 1.0, "nothing on the Magenta plate");
}

#[test]
fn color_plates_reports_an_unreadable_placed_file() {
    let _global = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("color-plates-incomplete");
    for (missing, expected) in [(true, Some(json!(true))), (false, None)] {
        let name = format!("color-plates-incomplete-{missing}");
        let src = dir.file(&format!("{name}.vectorcraft"));
        let saved = dir.file(&format!("{name}-parent.vectorcraft"));
        star_source(&src, &name);

        let mut s = session();
        let id = place(&mut s, &src);
        save(&mut s, &saved);
        if missing {
            std::fs::remove_file(&src).unwrap();
        }
        open(&mut s, &saved);
        let key = placed(&s, id).key;
        assert!(s.doc().unwrap().doc.images[&key].is_proxy());

        let reply = s.execute("color.plates", &json!({})).unwrap();
        assert_eq!(reply.get("incomplete"), expected.as_ref(), "missing {missing}: {reply}");
        let sample = s.execute("color.samplePlate", &json!({"x": 200, "y": 150, "plate": "Magenta"})).unwrap();
        assert_eq!(sample.get("incomplete"), reply.get("incomplete"), "missing {missing}: {sample}");
        let err = s.execute("view.separationsPreview", &json!({"only": "Unknown Ink"})).unwrap_err().to_string();
        assert!(err.contains("unknown plate `Unknown Ink`"), "missing {missing}: {err}");
        assert_eq!(err.contains("unknown plate `Unknown Ink` (a placed file could not be read)"), missing, "{err}");
    }
}

/// The thumbnail `file.place.info` draws lacks a CMYK image without the memory for its inks, and the
/// warnings say so.
#[test]
fn a_placed_files_thumbnail_says_that_it_lacks_an_image() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let mut d = Document::new(40.0, 40.0);
    d.images.insert("inks".into(), vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [184, 0, 95, 29].repeat(16)).unwrap()).unwrap());
    let (id, layer, xf) = (d.alloc_id(), d.layers[0].id, craft_geom::Affine::scale(10.0));
    let im = vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&d));
    let mut s = session();
    let mut lacks = |thumbnail: bool| {
        let mut p = json!({"name": "card.vectorcraft", "dataBase64": data});
        if thumbnail {
            p["thumbnail"] = json!(64);
        }
        let r = s.execute("file.place.info", &p).unwrap();
        r["warnings"].as_array().unwrap().contains(&json!(crate::cmd::rasterfx::UNDECODED))
    };
    assert!(with_image_room(1, || lacks(true)));
    assert!(!with_image_room(1, || lacks(false)), "nothing is drawn");
    assert!(!lacks(true), "the thumbnail shows the image");
}

/// The round calligraphic brush `Nib`, `size` points across.
fn nib(size: f64) -> vectorcraft_brush::Brush {
    let nib = vectorcraft_brush::Calligraphic { size, ..Default::default() };
    vectorcraft_brush::Brush { name: "Nib".into(), kind: vectorcraft_brush::BrushKind::Calligraphic(nib) }
}

/// A document whose 48 pt brush `Nib` draws nothing of its own, with a placed file: its 80 pt line
/// is drawn with the 8 pt brush of the same name in the file.
fn placed_nib(dir: &Folder) -> (Session, NodeId) {
    placed_nib_of(dir, "nib.vectorcraft", &[nib(8.0)], false)
}

/// [`placed_nib`] whose placed file `name` has the brushes `brushes`. With `masks`, the line is white
/// in the opacity mask of a black rectangle, which shows only where the line is.
fn placed_nib_of(dir: &Folder, name: &str, brushes: &[vectorcraft_brush::Brush], masks: bool) -> (Session, NodeId) {
    let src = dir.file(name);
    let mut d = Document::new(100.0, 60.0);
    vectorcraft_brush::store(&mut d, brushes);
    let ink = if masks { Color::WHITE } else { Color::BLACK };
    let mut line_look = Appearance::basic(Paint::None, Paint::solid(ink), 1.0);
    line_look.stroke_mut().unwrap().brush = Some("Nib".into());
    let mut art = Node::path(d.alloc_id(), shapes::line((10.0, 30.0).into(), (90.0, 30.0).into()), line_look);
    if masks {
        let mask = vectorcraft_doc::OpacityMask::new(art, true);
        art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 5.0, 90.0, 55.0)), look([0; 3]));
        art.extras_mut().mask = Some(Box::new(mask));
    }
    d.insert(Some(d.layers[0].id), 0, art).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    let mut s = session();
    let id = place(&mut s, &src);
    vectorcraft_brush::store(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), &[nib(48.0)]);
    (s, id)
}

/// [`placed_nib`] with the placed file moved by a Transform effect.
fn reshaped_nib(dir: &Folder) -> Session {
    let (mut s, id) = placed_nib(dir);
    s.execute("effect.apply", &json!({"ids": [id.0], "item": null, "effect": "distort.transform", "params": {"moveH": 10}})).unwrap();
    s
}

/// Expand Appearance makes one image of a placed file whose stroke has a brush of that file when each
/// copy of a Transform effect carries a blur or a shadow. The image shows the strokes with the
/// file's 8 pt brush, not with the document's 48 pt brush of the same name or as plain 1 pt strokes.
#[test]
fn expanding_shadowed_copies_of_a_placed_file_draws_them_with_its_own_brush() {
    let dir = Folder::new("placed-nib-copies");
    for (effect, params) in [("blur.gaussian", json!({"radius": 1})), ("stylize.dropShadow", json!({"x": 0, "y": 15, "blur": 0, "opacity": 100}))] {
        let (mut s, id) = placed_nib(&dir);
        s.execute("effect.apply", &json!({"ids": [id.0], "item": null, "effect": effect, "params": params})).unwrap();
        let copies = json!({"moveV": 40, "copies": 1});
        s.execute("effect.apply", &json!({"ids": [id.0], "item": null, "effect": "distort.transform", "params": copies})).unwrap();
        let before = picture(&s);
        let dark = |picture: &[u8], y: usize| picture_at(picture, 200, y)[0] < 128;
        // 3 pt from the middle of each line there is ink, and 8 pt above it there is none.
        let lines = |picture: &[u8]| [150, 190].map(|y| (dark(picture, y - 3), dark(picture, y - 8)));
        assert_eq!(lines(&before), [(true, false); 2], "{effect}: drawn with the file's brush");

        s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
        let expanded = &s.doc().unwrap().doc.node(id).unwrap().kind;
        assert!(matches!(expanded, NodeKind::Image(_)), "{effect}: {expanded:?}");
        let after = picture(&s);
        assert_eq!(lines(&after), [(true, false); 2], "{effect}: expanded");
        let share = changed(&before, &after);
        assert!(share < 0.005, "{effect}: {share} of the picture changed");
    }
}

/// A stroke that names a brush its file lacks draws plain, so Expand Appearance keeps its shadowed
/// copies as objects. The document's 48 pt brush of that name does not draw them, in the copies or in
/// their opacity masks, nor once the document is saved and opened again.
#[test]
fn expanding_shadowed_copies_of_a_placed_file_without_its_brush_keeps_them_objects() {
    let dir = Folder::new("placed-nib-missing-copies");
    for (name, masks) in [("missing.vectorcraft", false), ("missing-mask.vectorcraft", true)] {
        let (mut s, id) = placed_nib_of(&dir, name, &[], masks);
        let shadow = json!({"x": 0, "y": 15, "blur": 0, "opacity": 100});
        for (effect, params) in [("stylize.dropShadow", shadow), ("distort.transform", json!({"moveV": 40, "copies": 1}))] {
            s.execute("effect.apply", &json!({"ids": [id.0], "item": null, "effect": effect, "params": params})).unwrap();
        }
        // Whether each line has paint in its middle and 8 pt above it.
        let lines = |doc: &Document| {
            let picture = vectorcraft_render::Renderer::new().render_region(doc, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixels;
            [150, 190].map(|y| [y, y - 8].map(|y| picture_at(&picture, 200, y)[0] < 250))
        };
        assert_eq!(lines(&s.doc().unwrap().doc), [[true, false]; 2], "{name}: drawn as plain lines");

        s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let expanded = &doc.node(id).unwrap().kind;
        assert!(matches!(expanded, NodeKind::Group { .. }), "{name}: {expanded:?}");
        assert_eq!(lines(doc), [[true, false]; 2], "{name}: expanded as plain lines");
        let opened = vectorcraft_format::load(&vectorcraft_format::save_file(doc)).unwrap();
        assert_eq!(lines(&opened), [[true, false]; 2], "{name}: opened again");
    }
}

/// The box around the dark pixels of `region` of `doc`, drawn 400 pixels wide on white, in the
/// document's space.
fn ink(doc: &Document, region: Rect) -> Rect {
    let scale = 400.0 / region.width();
    let img = vectorcraft_render::Renderer::new().render_region(doc, region, scale, true);
    let mut ink: Option<Rect> = None;
    for y in 0..img.height {
        for x in 0..img.width {
            if img.pixel(x, y)[0] < 128 {
                let px = Rect::new(f64::from(x), f64::from(y), f64::from(x) + 1.0, f64::from(y) + 1.0);
                ink = Some(ink.map_or(px, |r| r.union(px)));
            }
        }
    }
    let ink = ink.expect("the line is drawn");
    let at = |x: f64, y: f64| (region.x0 + x / scale, region.y0 + y / scale);
    Rect::from_points(at(ink.x0, ink.y0), at(ink.x1, ink.y1))
}

/// Every vector format draws a reshaped placed file's stroke with the brush of that file: 88 points
/// long and 8 high. The document's brush of the same name is 48 high, a stroke without a brush 1.
/// With a shadow elsewhere in the document, the writer is given art whose effects are applied.
#[test]
fn vector_exports_draw_a_reshaped_placed_file_with_its_own_brushes() {
    let dir = Folder::new("placed-nib-exports");
    for (format, options, shadow) in [
        ("eps", json!({}), false),
        ("svg", json!({}), false),
        ("emf", json!({}), false),
        ("emf", json!({}), true),
        ("wmf", json!({}), false),
        ("cmx", json!({}), false),
        ("dxf", json!({}), false),
        ("ai", json!({"aiVersion": "7"}), false),
    ] {
        let case = format!("{format}, a shadow in the document: {shadow}");
        let mut s = reshaped_nib(&dir);
        if shadow {
            // Off the artboard, which the file covers.
            let r = s.execute("shape.rectangle", &json!({"x": -300, "y": 20, "width": 20, "height": 20})).unwrap();
            let params = json!({"x": 5, "y": 5, "blur": 0});
            s.execute("effect.apply", &json!({"ids": [r["id"]], "item": null, "effect": "stylize.dropShadow", "params": params})).unwrap();
        }
        let mut params = options;
        params["format"] = json!(format);
        let out = s.execute("document.export", &params).unwrap();
        let back = if format == "eps" {
            // What the page prints, not the document that the file carries.
            vectorcraft_eps::import_with(&decode(&out), false).unwrap().document
        } else {
            let data = out["text"].as_str().map_or_else(|| decode(&out), |text| text.as_bytes().to_vec());
            let mut opened = Session::new();
            let file = json!({"name": format!("art.{format}"), "dataBase64": vectorcraft_format::base64_encode(&data)});
            opened.execute("document.open", &file).unwrap();
            Document::clone(&opened.doc().unwrap().doc)
        };
        let art = back.art_bounds().unwrap();
        let ink = ink(&back, art.inflate(art.width() * 0.05, art.width() * 0.05));
        let share = ink.height() / ink.width();
        assert!((share - 8.0 / 88.0).abs() < 0.03, "{case}: {ink:?}");
    }
}

/// The canvas, an SVG export and Expand Appearance draw the brush art of a Repeat in a placed file alike:
/// the flat nib is 10 pt wide on the upright copies, in the file as it is and in the file turned by 90°.
#[test]
fn exports_draw_the_copies_of_a_placed_files_repeat_as_the_canvas_does() {
    use std::sync::Arc;

    let dir = Folder::new("placed-nib-repeat");
    let src = dir.file("repeat.vectorcraft");
    let mut d = Document::new(200.0, 200.0);
    let flat = vectorcraft_brush::Calligraphic { size: 10.0, roundness: 20.0, ..Default::default() };
    let kind = vectorcraft_brush::BrushKind::Calligraphic(flat);
    vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Nib".into(), kind }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Nib".into());
    // Four lines 60 pt from the middle of the page.
    let line = Node::path(d.alloc_id(), shapes::line((60.0, 40.0).into(), (140.0, 40.0).into()), look);
    let repeat = vectorcraft_doc::RepeatSpec::radial(vec![Arc::new(line)], 4, Some(60.0));
    let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
    d.insert(Some(d.layers[0].id), 0, repeat).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));

    let size = |doc: &Document| {
        let art = doc.art_bounds().unwrap();
        let ink = ink(doc, art.inflate(10.0, 10.0));
        (ink.width(), ink.height())
    };
    for (angle, (width, height)) in [(0, (130.0, 122.0)), (90, (122.0, 130.0))] {
        let mut s = session();
        let id = place(&mut s, &src);
        if angle != 0 {
            s.execute("object.rotate", &json!({"ids": [id.0], "angle": angle})).unwrap();
        }
        let canvas = size(&s.doc().unwrap().doc);
        let out = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
        let file = json!({"name": "art.svg", "dataBase64": vectorcraft_format::base64_encode(out["text"].as_str().unwrap().as_bytes())});
        let mut opened = Session::new();
        opened.execute("document.open", &file).unwrap();
        let exported = size(&opened.doc().unwrap().doc);

        let params = json!({"moveH": 10});
        s.execute("effect.apply", &json!({"ids": [id.0], "item": null, "effect": "distort.transform", "params": params})).unwrap();
        s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
        let expanded = size(&s.doc().unwrap().doc);
        for (what, (w, h)) in [("canvas", canvas), ("SVG", exported), ("expanded", expanded)] {
            assert!((w - width).abs() < 2.0 && (h - height).abs() < 2.0, "{what} at {angle}°: {w} by {h}");
        }
    }
}

/// A Rasterize effect that a Transform effect after it moves makes an image of the art as the canvas
/// draws it: a pattern whose tile is a placed file with an effect of its own keeps the symbol, the
/// pattern or the linked image that the file is drawn with.
#[test]
fn a_moved_rasterize_effect_keeps_the_resources_of_a_placed_pattern_tile() {
    use std::sync::Arc;
    use vectorcraft_doc::{Effect, PatternDef};

    let dir = Folder::new("placed-tile-rasterize");
    let transform = |by: f64| Effect { id: "distort.transform".into(), params: json!({"moveH": by}), visible: true };
    for resource in ["symbol", "pattern", "image"] {
        let src = dir.file(&format!("{resource}.vectorcraft"));
        match resource {
            "symbol" => star_source(&src, "a tile of a symbol"),
            "pattern" => {
                let mut d = Document::new(100.0, 50.0);
                let tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look(BLUE));
                d.patterns.push(PatternDef::new("Blue", vec![Arc::new(tile)]));
                let fill = Appearance::basic(Paint::Pattern { pattern: "Blue".into(), xf: Default::default() }, Paint::None, 0.0);
                let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), fill);
                d.insert(Some(d.layers[0].id), 0, art).unwrap();
                write(&src, &vectorcraft_format::save_file(&d));
            }
            _ => {
                let photo = dir.file("photo.png");
                write(&photo, &crate::tests_links::png(100, 50, BLUE));
                let mut inner = session();
                crate::tests_links::place(&mut inner, &photo);
                save(&mut inner, &src);
            }
        }
        let mut s = session();
        let id = place(&mut s, &src);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut tile = d.remove(id).unwrap();
        Arc::make_mut(&mut tile).appearance.effects.push(transform(1.0));
        d.patterns.push(PatternDef::new("Cards", vec![tile]));
        let mut fill = Appearance::basic(Paint::Pattern { pattern: "Cards".into(), xf: Default::default() }, Paint::None, 0.0);
        fill.effects = vec![Effect { id: "rasterize".into(), params: json!({}), visible: true }, transform(5.0)];
        let shape = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 75.0, 300.0, 225.0)), fill);
        d.insert(Some(d.layers[0].id), 0, shape).unwrap();
        assert!(near(centre_colour(d), BLUE), "{resource}: the canvas draws the tile");
        for (case, flat) in [("pixel", cmd::rasterfx::flatten_pixel_effects(d)), ("all", cmd::rasterfx::flatten_raster_effects(d))] {
            let shown = centre_colour(&flat.expect("the Rasterize effect becomes an image"));
            assert!(near(shown, BLUE), "{resource}, {case}: {shown:?}");
        }
    }
}

#[test]
fn the_preview_is_saved_so_the_document_shows_it_without_its_file() {
    let dir = Folder::new("placed-saved");
    let src = dir.file("logo.vectorcraft");
    // Content of its own: files read are cached by content, and this one is removed.
    source(&src, 100.0, 50.0, RED, 2);
    let mut s = session();
    let id = place(&mut s, &src);
    let doc_path = dir.file("poster/poster.vectorcraft");
    std::fs::create_dir_all(dir.file("poster")).unwrap();
    save(&mut s, &doc_path);
    let saved: Value = serde_json::from_slice(&std::fs::read(&doc_path).unwrap()).unwrap();
    let kind = &saved["document"]["layers"][0]["kind"]["children"][0]["kind"];
    assert_eq!(kind["type"], "placeddocument");
    assert_eq!(kind["link"]["relative"], "../logo.vectorcraft");
    let key = kind["key"].as_str().unwrap();
    let entry = &saved["images"][key];
    assert_eq!((entry["proxy"].as_bool(), entry["mime"].as_str()), (Some(true), Some("image/jpeg")), "the preview, as JPEG (opaque)");
    // Include Linked Files keeps the file itself.
    let full = file_json(&decode(&s.execute("document.serialize", &json!({"format": "vectorcraft", "includeLinked": true})).unwrap()));
    assert_eq!((full["images"][key]["proxy"].clone(), full["images"][key]["mime"].as_str()), (Value::Null, Some("application/json")));
    std::fs::remove_file(&src).unwrap();
    let r = open(&mut s, &doc_path);
    assert_eq!(r["missingLinks"].as_array().map(Vec::len), Some(1), "{r}");
    assert_eq!(placed(&s, id).link.path, src);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED), "shown from the saved preview");
    assert_eq!(s.execute("links.check", &json!({})).unwrap()["missing"], 1);
    // Output with the file gone: the preview, with a warning.
    let png = s.execute("document.serialize", &json!({"format": "png"})).unwrap();
    assert!(png["warnings"].to_string().contains("1 placed document output as its preview"), "{png}");
    let [r, g, b, _] = craft_image_codecs::decode(&decode(&png))
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8()
        .get_pixel(200, 150)
        .0;
    assert!(near([r, g, b], RED), "{:?}", [r, g, b]);
    // Saved for older apps: the art it shows (here its preview), as plain objects.
    let old: Value =
        serde_json::from_slice(&decode(&s.execute("document.serialize", &json!({"format": "vectorcraft", "version": 2})).unwrap())).unwrap();
    let old = old["document"]["layers"][0]["kind"]["children"][0].to_string();
    assert!(old.contains("\"image\"") && !old.contains("placeddocument"), "{old}");
}

#[test]
fn ai_export_preserves_placed_links_while_drawing_full_art_or_previews() {
    for missing in [false, true] {
        let dir = Folder::new(&format!("placed-ai-editable-{missing}"));
        let src = dir.file("logo.vectorcraft");
        star_source(&src, &format!("placed-ai-editable-{missing}"));
        settle(&src);
        let mut s = session();
        let id = place(&mut s, &src);
        let parent = dir.file("parent.vectorcraft");
        save(&mut s, &parent);
        if missing {
            std::fs::remove_file(&src).unwrap();
        }
        open(&mut s, &parent);
        let original = placed(&s, id);
        for pdf_compatible in [true, false] {
            for (command, include_linked) in
                [("document.export", false), ("document.export", true), ("document.serialize", false), ("document.serialize", true)]
            {
                let out = s.execute(command, &json!({"format": "ai", "pdfCompatible": pdf_compatible, "includeLinked": include_linked})).unwrap();
                let bytes = decode(&out);
                let editing = vectorcraft_pdf::editing(&bytes).unwrap();
                let native = vectorcraft_format::load(&editing.data).unwrap();
                assert_eq!(
                    native.images[&original.key].is_proxy(),
                    missing || !include_linked,
                    "Include Linked Files retains available source bytes"
                );
                if pdf_compatible {
                    let (images, paths) = pdf_contents(&bytes);
                    if missing {
                        assert!(images > 0, "the missing file draws its preview");
                        assert!(out["warnings"].to_string().contains("1 placed document output as its preview"));
                    } else {
                        assert_eq!(images, 0, "the PDF uses the file's vectors");
                        assert!(paths > 0);
                    }
                }
                let mut restored = session();
                let result = restored
                    .execute("document.open", &json!({"name": "export.ai", "dataBase64": vectorcraft_format::base64_encode(&bytes)}))
                    .unwrap();
                assert_eq!(result["restored"], true);
                assert_eq!(placed(&restored, id), original, "link metadata stays editable");
                assert_eq!(placed(&s, id), original, "export leaves the source intact");
                if missing {
                    assert_eq!(restored.execute("links.check", &json!({})).unwrap()["missing"], 1);
                    let replacement = dir.file("replacement.vectorcraft");
                    source(&replacement, 100.0, 50.0, BLUE, 1);
                    let relinked = restored.execute("links.relink", &json!({"ids": [id.0], "path": replacement})).unwrap();
                    assert_eq!(relinked["relinked"], json!([id.0]));
                    assert_eq!(placed(&restored, id).link.path, replacement);
                }
            }
        }
    }
}

#[test]
fn ai_export_public_aliases_preserve_missing_placed_links() {
    let dir = Folder::new("placed-ai-public-aliases-latest");
    let src = dir.file("logo.vectorcraft");
    star_source(&src, "placed-ai-public-aliases-latest-unique");
    let mut s = session();
    let id = place(&mut s, &src);
    let parent = dir.file("parent.vectorcraft");
    save(&mut s, &parent);
    std::fs::remove_file(&src).unwrap();
    open(&mut s, &parent);
    let original = placed(&s, id);
    assert!(s.doc().unwrap().doc.images[&original.key].is_proxy());

    for alias in
        ["vectorcraft", ".vectorcraft", "VECTORCRAFT", "drawcraft", ".DRAWCRAFT", "template", "vctemplate", ".VCTEMPLATE", "ai", ".ai", "AI", ".AI"]
    {
        let canonical = cmd::fileio::format(alias).unwrap().id;
        let enc = cmd::fileio::encode_all(&s.doc().unwrap().doc, alias, &json!({"pdfCompatible": false, "includeLinked": false})).unwrap();
        let bytes = &enc.files[0].1;
        let raw = if canonical == "ai" { vectorcraft_pdf::editing(bytes).unwrap().data } else { bytes.clone() };
        let native = vectorcraft_format::load(&raw).unwrap();
        assert!(
            matches!(&native.node(id).unwrap().kind, NodeKind::PlacedDocument(p) if **p == original),
            "{alias}: preparation discarded the editable placed link"
        );
        assert!(native.images[&original.key].is_proxy(), "{alias}");
        assert_eq!(placed(&s, id), original, "{alias}: source changed");
    }
}

/// Include Linked Files must retain relinkable objects when only their previews are available.
#[test]
fn native_included_links_keep_missing_placed_documents_editable() {
    for missing in [true, false] {
        let dir = Folder::new(&format!("native-included-links-{missing}"));
        let src = dir.file("logo.vectorcraft");
        star_source(&src, &format!("native-included-links-{missing}"));
        let source_bytes = std::fs::read(&src).unwrap();
        let mut s = session();
        let id = place(&mut s, &src);
        let parent = decode(&s.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap());
        if missing {
            std::fs::remove_file(&src).unwrap();
        }
        s.execute("document.open", &json!({"name": "parent.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&parent)})).unwrap();
        let original = placed(&s, id);
        assert!(s.doc().unwrap().doc.images[&original.key].is_proxy());
        let before = s.execute("document.json", &json!({})).unwrap();
        for format in ["vectorcraft", "template"] {
            for command in ["document.serialize", "document.export", "document.save"] {
                for include_linked in [true, false] {
                    let out = s.execute(command, &json!({"format": format, "includeLinked": include_linked, "compress": false})).unwrap();
                    let bytes = decode(&out);
                    let native = vectorcraft_format::load(&bytes).unwrap();
                    assert_eq!(file_json(&bytes)["version"], vectorcraft_format::LIVE_STAR_SINCE);
                    assert!(
                        matches!(&native.node(id).unwrap().kind, NodeKind::PlacedDocument(p) if **p == original),
                        "{command}/{format}/{missing}/{include_linked}: discarded the editable link"
                    );
                    let blob = &native.images[&original.key];
                    assert_eq!(blob.is_proxy(), missing || !include_linked);
                    if !missing && include_linked {
                        assert_eq!(blob.bytes.as_slice(), source_bytes.as_slice());
                    }
                    assert_eq!(s.execute("document.json", &json!({})).unwrap(), before);
                    if missing && include_linked {
                        let mut restored = Session::new();
                        restored
                            .execute(
                                "document.open",
                                &json!({"name": "included.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)}),
                            )
                            .unwrap();
                        assert_eq!(placed(&restored, id), original);
                        assert_eq!(restored.execute("links.check", &json!({})).unwrap()["missing"], 1);
                        let replacement = dir.file("replacement.vectorcraft");
                        source(&replacement, 100.0, 50.0, BLUE, 1);
                        assert_eq!(
                            restored.execute("links.relink", &json!({"ids": [id.0], "path": replacement})).unwrap()["relinked"],
                            json!([id.0])
                        );
                        assert_eq!(placed(&restored, id).link.path, replacement);
                    }
                }
            }
        }
    }
}

/// Output prepared by a caller that may not read the placed file shows its preview, not the full
/// art an earlier caller that could read it left cached.
#[test]
fn a_confined_export_does_not_reuse_full_art_read_for_another_caller() {
    let dir = Folder::new("placed-confined");
    let other = Folder::new("placed-confined-other");
    let src = dir.file("src.vectorcraft");
    source(&src, 100.0, 50.0, BLUE, 0);
    let mut s = session();
    place(&mut s, &src);
    // As a document saved with previews opens: each placed file's blob holds only its preview.
    for b in std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.values_mut() {
        if let Some(p) = b.proxy.clone() {
            b.bytes = p;
        }
    }
    let d = s.doc().unwrap().doc.clone();
    let preview = |d: &Document| d.images.keys().any(|k| k.starts_with(vectorcraft_doc::placed_document::RESOURCE_PREFIX) && k.ends_with("/preview"));
    assert!(!preview(&d.with_placed_art()), "the file is read in full");
    let roots = crate::file_access::AutomationRoots::new(&[&other.0], &[]).unwrap().unwrap();
    let confined = crate::file_access::confine(Some(&roots), || d.with_placed_art().into_owned());
    assert!(preview(&confined), "only the preview shows");
}

#[test]
fn a_document_saved_with_previews_outputs_its_files_art() {
    let dir = Folder::new("placed-preview-output");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    open(&mut s, &doc_path);
    let key = placed(&s, id).key;
    assert!(s.doc().unwrap().doc.images[&key].is_proxy(), "opened with the preview only");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    // Output reads the file again: vectors, no warning.
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    assert_eq!(svg["warnings"], json!([]), "{}", svg["warnings"]);
    let text = svg["text"].as_str().unwrap();
    assert!(!text.contains("<image") && (text.contains("<path") || text.contains("<rect")), "vectors");
    // So does saving with Include Linked Files, and the document stays as it was.
    let full = file_json(&decode(&s.execute("document.serialize", &json!({"format": "vectorcraft", "includeLinked": true})).unwrap()));
    assert_eq!(full["images"][&key]["mime"], "application/json");
    assert!(s.doc().unwrap().doc.images[&key].is_proxy());
}

#[test]
fn a_changed_file_is_modified_and_update_links_reads_it_again() {
    let dir = Folder::new("placed-update");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    let before = bounds(&s, id);
    let c = s.execute("links.check", &json!({})).unwrap();
    assert_eq!((c["modified"].as_u64(), c["links"][0]["status"].as_str()), (Some(0), Some("ok")), "{c}");
    let list = s.execute("links.list", &json!({})).unwrap();
    let row = &list["links"][0];
    assert_eq!((row["format"].as_str(), row["document"].as_bool(), row["status"].as_str()), (Some("VectorCraft"), Some(true), Some("ok")), "{row}");
    // A blue document, wider, and a different file size.
    source(&src, 200.0, 50.0, BLUE, 1);
    assert_eq!(s.execute("links.check", &json!({})).unwrap()["links"][0]["status"], "modified");
    // Until updated, it shows (and outputs) the file as it read it.
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    assert_eq!(svg["warnings"], json!([]));
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    let u = s.execute("links.update", &json!({})).unwrap();
    assert_eq!(u["updated"], json!([id.0]), "{u}");
    assert_eq!(placed(&s, id).width, 200.0);
    assert_eq!(bounds(&s, id), before, "keeps its bounds");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    assert_eq!(s.execute("links.check", &json!({})).unwrap()["modified"], 0);
    // One undo step.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

#[test]
fn update_links_on_open_reads_a_modified_file_again() {
    let dir = Folder::new("placed-open");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    place(&mut s, &src);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    source(&src, 100.0, 50.0, BLUE, 1);
    // Ask When Modified (the default): reported, left as it was.
    let r = open(&mut s, &doc_path);
    assert_eq!(r["modifiedLinks"].as_array().map(Vec::len), Some(1), "{r}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    // Automatically: read again as the document opens.
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let r = open(&mut s, &doc_path);
    assert_eq!(r["updatedLinks"].as_array().map(Vec::len), Some(1), "{r}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
}

/// A placed document whose link keeps no size or hash and whose file's bytes are gone shows no
/// preview: resolving its links reports the file as modified and leaves the object as it is.
#[test]
fn a_placed_document_without_its_bytes_or_a_hash_is_reported_not_read() {
    let dir = Folder::new("placed-no-hash");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    let key = placed(&s, id).key;
    let mut d = (*s.doc().unwrap().doc).clone();
    d.images.remove(&key);
    let Some(NodeKind::PlacedDocument(p)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("a placed document") };
    p.link.hash = None;
    p.link.size = None;
    let r = crate::cmd::links::resolve(&mut d, crate::cmd::links::LinkBase::file(None), false, false).to_json();
    assert_eq!(r["modifiedLinks"].as_array().map(Vec::len), Some(1), "{r}");
    assert!(!d.images.contains_key(&key), "not read");
}

#[test]
fn relink_points_a_placed_document_at_another_file() {
    let dir = Folder::new("placed-relink");
    let (a, b) = (dir.file("a.vectorcraft"), dir.file("b.vectorcraft"));
    source(&a, 100.0, 50.0, RED, 0);
    source(&b, 100.0, 50.0, BLUE, 0);
    let mut s = session();
    let id = place(&mut s, &a);
    let r = s.execute("links.relink", &json!({"ids": [id.0], "path": b})).unwrap();
    assert_eq!(r["relinked"], json!([id.0]), "{r}");
    assert_eq!(placed(&s, id).link.path, b);
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
}

/// The linear part of `xf` (its scale, turn and skew).
fn linear(xf: craft_geom::Affine) -> [f64; 4] {
    let [a, b, c, d, ..] = xf.as_coeffs();
    [a, b, c, d]
}

fn same_linear(a: [f64; 4], b: [f64; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
}

fn same_point(a: craft_geom::Point, b: craft_geom::Point) -> bool {
    (a - b).hypot() < 1e-6
}

/// Replace swaps a placed document that was scaled out of proportion and turned for each kind of
/// art (a raster image, another placed page, vector art): the new art takes the old box's center,
/// scale and turn relative to its 100% size, the stacking place, and one Undo brings the old
/// object back (#11329).
#[test]
fn replace_keeps_a_placed_documents_scale_and_turn() {
    let dir = Folder::new("placed-replace");
    let (page, other) = (dir.file("page.vectorcraft"), dir.file("other.vectorcraft"));
    source(&page, 200.0, 100.0, RED, 0);
    source(&other, 60.0, 40.0, BLUE, 0);
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20" viewBox="0 0 40 20"><path d="M0 0 L40 0 L40 20 L0 20 Z" fill="#00f"/></svg>"##;
    let data = |name: &str, bytes: &[u8]| json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)});
    let replacements = [data("dot.png", &crate::tests_links::png(20, 10, BLUE)), json!({"path": other}), data("art.svg", svg)];
    for with in replacements {
        let mut s = session();
        let old = place(&mut s, &page);
        s.execute("object.scale", &json!({"sx": 50, "sy": 150})).unwrap();
        s.execute("object.rotate", &json!({"angle": 30})).unwrap();
        let before = placed(&s, old);
        let (turn, centre) = (linear(before.xf), before.xf * before.natural().center());
        assert!(turn[1].abs() > 0.1 && (turn[0].hypot(turn[1]) - turn[2].hypot(turn[3])).abs() > 0.1, "turned and out of proportion: {turn:?}");
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        s.execute("select.set", &json!({"ids": [old.0]})).unwrap();
        let mut params = with.clone();
        params["replace"] = json!(true);
        let r = s.execute("file.place", &params).unwrap();
        let id = NodeId(r["ids"][0].as_u64().unwrap());
        let doc = &s.doc().unwrap().doc;
        let top = doc.layers[0].children().unwrap();
        assert_eq!((top.len(), top[0].id), (2, id), "{with}: same place in the stacking order");
        let n = doc.node(id).unwrap();
        match &n.kind {
            NodeKind::Image(im) => {
                assert!(same_linear(linear(im.xf), turn), "{with}: {:?} vs {turn:?}", im.xf);
                assert!(same_point(im.xf * craft_geom::Point::new(10.0, 5.0), centre), "{with}");
            }
            NodeKind::PlacedDocument(p) => {
                assert!(same_linear(linear(p.xf), turn), "{with}: {:?} vs {turn:?}", p.xf);
                assert!(same_point(p.xf * p.natural().center(), centre), "{with}");
            }
            _ => {
                // The 40×20 square under the same scale and turn.
                let want =
                    craft_geom::Affine::new([turn[0], turn[1], turn[2], turn[3], 0.0, 0.0]).transform_rect_bbox(Rect::new(0.0, 0.0, 40.0, 20.0));
                let got = n.geometric_bounds().unwrap();
                assert!(same_point(got.center(), centre), "{with}: {got:?}");
                assert!((got.width() - want.width()).abs() < 1e-6 && (got.height() - want.height()).abs() < 1e-6, "{with}: {got:?} vs {want:?}");
            }
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(placed(&s, old), before, "{with}: one Undo brings the placed document back");
    }
}

/// Missing Links from This Folder finds a missing placed document by name, except with copy, which
/// takes images only: the placed document then stays as it is.
#[test]
fn relink_missing_in_folder_finds_placed_documents_except_with_copy() {
    let dir = Folder::new("placed-missing-folder");
    let (doc_file, pic) = (dir.file("art/a.vectorcraft"), dir.file("art/photo.png"));
    write(&pic, &crate::tests_links::png(60, 30, RED));
    source(&doc_file, 100.0, 50.0, RED, 0);
    let mut s = session();
    let (placed_id, image_id) = (place(&mut s, &doc_file), place(&mut s, &pic));
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(&doc_file).unwrap();
    std::fs::remove_file(&pic).unwrap();
    open(&mut s, &doc_path);
    let found = dir.0.join("found");
    let chosen = found.join("renamed.png").to_string_lossy().into_owned();
    write(&chosen, &crate::tests_links::png(60, 30, BLUE));
    source(&found.join("a.vectorcraft").to_string_lossy(), 100.0, 50.0, BLUE, 0);
    let p = json!({"ids": [image_id.0], "path": chosen, "scope": "missingInFolder", "copy": true});
    let r = s.execute("links.relink", &p).unwrap();
    assert_eq!(r["relinked"], json!([image_id.0]), "{r}");
    assert_eq!(placed(&s, placed_id).link.path, doc_file, "copy leaves the placed document");
    s.execute("edit.undo", &json!({})).unwrap();
    let p = json!({"ids": [image_id.0], "path": chosen, "scope": "missingInFolder"});
    let r = s.execute("links.relink", &p).unwrap();
    assert_eq!(r["relinked"], json!([image_id.0, placed_id.0]), "{r}");
}

#[test]
fn a_pdf_page_placed_without_link_is_embedded() {
    let dir = Folder::new("placed-pdf-embedded");
    let src = dir.file("flyer.pdf");
    pdf_source(&src, "pdf", &[RED], 0);
    let mut s = session();
    let r = s.execute("file.place", &json!({"path": src, "link": false, "at": [200, 150]})).unwrap();
    assert_eq!(r["linked"], false, "{r}");
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
    assert_eq!(n.kind_label(), "Clip Group");
    assert!(!s.doc().unwrap().doc.has_placed());
    // Text asked for as outlines is embedded with Link too.
    let r = s.execute("file.place", &json!({"path": src, "textAs": "outlines"})).unwrap();
    assert_eq!(r["linked"], false, "{r}");
    assert!(!s.doc().unwrap().doc.has_placed());
}

#[test]
fn with_link_a_pdf_page_places_linked() {
    let dir = Folder::new("placed-pdf-linked");
    let src = dir.file("flyer.pdf");
    pdf_source(&src, "pdf", &[RED], 0);
    let mut s = session();
    let id = place(&mut s, &src);
    let p = placed(&s, id);
    assert_eq!((p.link.path.as_str(), p.link.page, p.bounding), (src.as_str(), Some(1), false), "{p:?}");
    assert!((p.width - 100.0).abs() < 1e-6 && (p.height - 50.0).abs() < 1e-6, "{p:?}");
    assert_eq!(bounds(&s, id), Rect::new(150.0, 125.0, 250.0, 175.0));
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    let row = &s.execute("links.list", &json!({})).unwrap()["links"][0];
    assert_eq!((row["format"].as_str(), row["document"].as_bool(), row["status"].as_str()), (Some("PDF"), Some(true), Some("ok")), "{row}");
    assert_eq!(s.doc().unwrap().doc.images[&p.key].mime, "application/pdf");
    // Break Link gives the group placing it without Link gives.
    let r = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(r["embedded"], json!([id.0]), "{r}");
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().kind_label(), "Clip Group");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

/// A Pathfinder effect on a placed document without a 3D effect does nothing. Break Link and Expand
/// leave it off the group of the art, which they make as they do without it, and keep a hidden one
/// listed. Break Link keeps it for the faces that a visible 3D effect builds.
#[test]
fn an_editable_copy_leaves_out_the_placed_documents_pathfinder_effect() {
    let dir = Folder::new("placed-pathfinder-effect");
    let src = dir.file("src.vectorcraft");
    source(&src, 100.0, 50.0, RED, 1);
    let effect = |visible| vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: json!({}), visible };
    let copy = |command: &str, effects: Vec<vectorcraft_doc::Effect>| {
        let mut s = session();
        let id = place(&mut s, &src);
        s.edit("test", |d, _| {
            d.node_mut(id).unwrap().appearance.effects = effects;
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute(command, &json!({})).unwrap();
        s.doc().unwrap().doc.node(id).cloned().unwrap()
    };
    for command in ["links.embed", "object.expand"] {
        let plain = copy(command, vec![]);
        assert!(matches!(plain.kind, NodeKind::Group { .. }), "{command}");
        assert!(copy(command, vec![effect(true)]) == plain, "{command}: the art it gives without the effect");
    }
    assert_eq!(copy("links.embed", vec![effect(true), effect(false)]).appearance.effects, [effect(false)]);
    let extrude = |visible| vectorcraft_doc::Effect { id: "threeD.extrude".into(), params: json!({}), visible };
    let solid = [extrude(true), effect(true)];
    assert_eq!(copy("links.embed", solid.to_vec()).appearance.effects, solid);
    assert_eq!(copy("links.embed", vec![extrude(false), effect(true)]).appearance.effects, [extrude(false)]);
}

/// The colour at the centre of `r` in `doc`.
fn colour_at(doc: &Document, r: Rect) -> [u8; 3] {
    let img = vectorcraft_render::Renderer::new().render_region(doc, r, 1.0, true);
    let [red, g, b, _] = img.pixel((r.width() / 2.0) as u32, (r.height() / 2.0) as u32);
    [red, g, b]
}

#[test]
fn link_pages_opens_each_picked_pdf_page_as_a_linked_placed_document() {
    let dir = Folder::new("open-pdf-link-pages");
    let src = dir.file("flyer.pdf");
    pdf_source(&src, "pdf", &[RED, BLUE, RED], 0);
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"path": src, "linkPages": true, "pages": "2-3"})).unwrap();
    assert_eq!((r["format"].as_str(), r["restored"].as_bool()), (Some("pdf"), Some(false)), "{r}");
    let st = s.doc().unwrap();
    assert_eq!(st.path, None, "Save asks for a name instead of writing over the PDF");
    let d = &st.doc;
    let boards: Vec<Rect> = d.artboards.iter().map(|a| a.rect).collect();
    assert_eq!(boards, [Rect::new(0.0, 0.0, 100.0, 50.0), Rect::new(136.0, 0.0, 236.0, 50.0)]);
    let layers: Vec<_> = d.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
    assert_eq!(layers, ["Page 2", "Page 3"]);
    let mut ids = vec![];
    for (layer, (page, board)) in d.layers.iter().zip([(2, boards[0]), (3, boards[1])]) {
        let kids = layer.children().unwrap();
        assert_eq!(kids.len(), 1);
        let p = placed(&s, kids[0].id);
        assert_eq!((p.link.path.as_str(), p.link.page, p.bounding), (src.as_str(), Some(page), false), "{p:?}");
        assert_eq!(bounds(&s, kids[0].id), board);
        ids.push(kids[0].id);
    }
    assert!(near(colour_at(d, boards[0]), BLUE));
    assert!(near(colour_at(d, boards[1]), RED));
    let links = s.execute("links.list", &json!({})).unwrap()["links"].clone();
    assert_eq!(links.as_array().map(Vec::len), Some(2), "{links}");
    assert!(links.as_array().unwrap().iter().all(|row| row["document"] == true && row["status"] == "ok"), "{links}");
    // Embed makes a page editable art.
    s.execute("links.embed", &json!({"ids": [ids[0].0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.node(ids[0]).unwrap().kind_label(), "Clip Group");
    assert_eq!(bounds(&s, ids[0]), boards[0]);
    assert!(near(colour_at(d, boards[0]), BLUE));
    // Every page, with the art's bounds as the artboard.
    s.execute("document.open", &json!({"path": src, "linkPages": true, "cropTo": "bounding"})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.artboards.len(), 3);
    assert!(d.layers.iter().flat_map(|l| l.children().unwrap()).all(|n| matches!(&n.kind, NodeKind::PlacedDocument(p) if p.bounding)));
}

#[test]
fn linked_pages_share_one_copy_of_the_file_and_open_in_the_pages_color_mode() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let dir = Folder::new("open-pdf-link-pages-cmyk");
    let src = dir.file("cmyk.pdf");
    let page = || PdfPage::new(100.0, 50.0, "0 0.5 1 0 k 0 0 100 50 re f");
    write(&src, &pdf(&[page(), page(), page()], None));
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": src, "linkPages": true})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.color_mode, vectorcraft_doc::ColorMode::Cmyk, "pages painted in CMYK open as a CMYK document");
    let blobs: Vec<_> = d.images.values().map(|b| b.bytes.clone()).collect();
    assert_eq!(blobs.len(), 3);
    assert!(blobs.iter().all(|b| std::sync::Arc::ptr_eq(b, &blobs[0])), "one copy of the file for every page");
    s.execute("document.open", &json!({"path": src, "linkPages": true, "colorMode": "rgb"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.color_mode, vectorcraft_doc::ColorMode::Rgb, "colorMode wins");
}

#[test]
fn linked_pages_of_a_file_with_editing_data_keep_an_explicit_crop_box() {
    let dir = Folder::new("open-pdf-link-pages-explicit-crop");
    let src = dir.file("editable.ai");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    s.execute(
        "file.saveAs",
        &json!({"path": src, "format": "ai", "preserveEditing": true,
            "bleed": {"useDocument": false, "top": 10, "bottom": 10, "left": 10, "right": 10}}),
    )
    .unwrap();
    assert!(vectorcraft_pdf::has_illustrator_data(&std::fs::read(&src).unwrap(), None));
    let board = |s: &Session| {
        let r = s.doc().unwrap().doc.artboards[0].rect;
        (r.width(), r.height())
    };
    // No box named: the trim box, as the file opens as art.
    s.execute("document.open", &json!({"path": src, "linkPages": true})).unwrap();
    assert_eq!(board(&s), (100.0, 50.0));
    s.execute("document.open", &json!({"path": src, "linkPages": true, "cropTo": "trim"})).unwrap();
    assert_eq!(board(&s), (100.0, 50.0));
    // An explicit crop box is the crop box, which takes in the bleed.
    s.execute("document.open", &json!({"path": src, "linkPages": true, "cropTo": "crop"})).unwrap();
    let (w, h) = board(&s);
    assert!(w > 100.0 && h > 50.0, "{w} x {h}");
    s.execute("document.open", &json!({"path": src, "linkPages": true, "crop": "crop"})).unwrap();
    assert_eq!(board(&s), (w, h));
}

#[test]
fn linked_pages_with_only_a_native_attachment_default_to_crop_boxes() {
    let dir = Folder::new("open-pdf-link-pages-native-crop");
    let src = dir.file("editable.pdf");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    s.execute(
        "document.exportPdf",
        &json!({"path": src, "preserveEditing": true,
            "bleed": {"useDocument": false, "top": 10, "bottom": 10, "left": 10, "right": 10}}),
    )
    .unwrap();
    let bytes = std::fs::read(&src).unwrap();
    assert!(vectorcraft_pdf::editing(&bytes).is_some_and(|e| e.intact));
    assert!(!vectorcraft_pdf::has_illustrator_data(&bytes, None));
    let board = |s: &Session| {
        let r = s.doc().unwrap().doc.artboards[0].rect;
        (r.width(), r.height())
    };
    s.execute("document.open", &json!({"path": src, "linkPages": true})).unwrap();
    let (w, h) = board(&s);
    assert!(w > 100.0 && h > 50.0, "{w} x {h}");
    for key in ["cropTo", "crop"] {
        let mut params = json!({"path": src, "linkPages": true});
        params[key] = json!("crop");
        s.execute("document.open", &params).unwrap();
        assert_eq!(board(&s), (w, h), "{key}");
    }
    s.execute("document.open", &json!({"path": src, "linkPages": true, "cropTo": "trim"})).unwrap();
    assert_eq!(board(&s), (100.0, 50.0));
}

#[test]
fn linked_pages_read_the_file_once_and_a_blank_page_keeps_its_crop_box() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let dir = Folder::new("open-pdf-link-pages-blank");
    let src = dir.file("blank.pdf");
    let art = || PdfPage::new(100.0, 50.0, "1 0 0 rg 10 10 20 20 re f");
    write(&src, &pdf(&[art(), PdfPage::new(80.0, 40.0, ""), art()], None));
    let mut s = Session::new();
    // A freed buffer that had the blob's address may have been read before, in another test.
    let mark = vectorcraft_pdf::read_mark();
    s.execute("document.open", &json!({"path": src, "linkPages": true, "cropTo": "bounding"})).unwrap();
    let d = &s.doc().unwrap().doc;
    let boards: Vec<Rect> = d.artboards.iter().map(|a| a.rect).collect();
    assert_eq!(boards.len(), 3, "{boards:?}");
    assert_eq!((boards[0].width(), boards[0].height()), (20.0, 20.0), "the art's bounds");
    assert_eq!((boards[1].width(), boards[1].height()), (80.0, 40.0), "the blank page's crop box");
    // Every page's blob keeps the buffer the file was opened from. A page that read the file again
    // would add to the count, and a second copy of the file would have none.
    let blob = d.images.values().next().map(|b| b.bytes.clone()).unwrap();
    assert_eq!(vectorcraft_pdf::reads_of_since(&blob, mark), 1, "the pages are read from the file read once");
}

#[test]
fn a_failed_page_read_only_reports_the_steps_of_the_outer_open() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use vectorcraft_doc::cancel::{self, CancelToken, ProgressSink};
    use vectorcraft_testkit::pdf::{PdfPage, pdf};

    let dir = Folder::new("open-pdf-link-pages-broken");
    let src = dir.file("broken.pdf");
    let art = PdfPage::new(100.0, 50.0, "1 0 0 rg 10 10 20 20 re f");
    let broken = PdfPage::new(100.0, 50.0, "1 0 0 rg 10 10 20 20 re f (unfinished");
    write(&src, &pdf(&[broken, art.clone(), art], None));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let reports = seen.clone();
    let sink: ProgressSink = Rc::new(move |done, total, what| {
        if what == vectorcraft_pdf::PAGE_STEP {
            reports.borrow_mut().push((done, total));
        }
    });
    let mut s = Session::new();
    let result = cancel::scope(&CancelToken::new(), Some(sink.clone()), || {
        s.execute("document.open", &json!({"path": src, "linkPages": true, "pages": "1, 3"}))
    });
    assert!(result.is_err());
    assert_eq!(*seen.borrow(), [(0, 2)], "only the linked-page loop reports a step");
    seen.borrow_mut().clear();

    let mut s = session();
    let result = cancel::scope(&CancelToken::new(), Some(sink), || s.execute("file.place", &json!({"path": src, "page": 1})));
    assert!(result.unwrap_err().to_string().contains("PDF content is incomplete"));
    assert!(seen.borrow().is_empty(), "placing one page reports no steps");
}

#[test]
fn opening_malformed_linked_pages_with_a_raised_token_returns_cancellation() {
    use vectorcraft_doc::cancel::{self, CancelToken};

    let dir = Folder::new("open-canceled-linked-pages");
    let src = dir.file("broken.pdf");
    write(&src, b"%PDF-1.7\n");
    let mut s = Session::new();
    let token = CancelToken::new();
    token.cancel();
    let result = cancel::scope(&token, None, || s.execute("document.open", &json!({"path": src, "linkPages": true})));
    assert!(matches!(result, Err(EngineError::Cancelled)), "{result:?}");
}

#[test]
fn link_pages_is_refused_without_a_path_for_other_files_and_with_a_password_or_outlines() {
    let dir = Folder::new("open-pdf-link-pages-refused");
    let src = dir.file("flyer.pdf");
    pdf_source(&src, "pdf", &[RED, BLUE], 0);
    let bytes = std::fs::read(&src).unwrap();
    let logo = dir.file("logo.vectorcraft");
    source(&logo, 100.0, 50.0, RED, 0);
    let mut s = Session::new();
    let cases = [
        (json!({"name": "flyer.pdf", "dataBase64": vectorcraft_format::base64_encode(&bytes), "linkPages": true}), "needs the file's path"),
        (json!({"path": logo, "linkPages": true}), "isn't a PDF"),
        (json!({"path": src, "linkPages": true, "password": "secret"}), "password"),
        (json!({"path": src, "linkPages": true, "textAs": "outlines"}), "textAs: outlines"),
        (json!({"path": src, "linkPages": "yes"}), "linkPages must be true or false"),
        (json!({"path": src, "linkPages": true, "pages": "3"}), "pages:"),
    ];
    for (p, says) in cases {
        let e = s.execute("document.open", &p).unwrap_err().to_string();
        assert!(e.contains(says), "{p}: {e}");
    }
    assert!(s.documents().is_empty(), "nothing opened");
    // Off, the pages open as editable art.
    s.execute("document.open", &json!({"path": src, "linkPages": false})).unwrap();
    assert!(!s.doc().unwrap().doc.has_placed());
}

#[test]
fn a_changed_pdf_is_modified_and_update_links_reads_it_again() {
    let dir = Folder::new("placed-pdf-update");
    let src = dir.file("flyer.pdf");
    pdf_source(&src, "pdf", &[RED], 0);
    let mut s = session();
    let id = place(&mut s, &src);
    pdf_source(&src, "pdf", &[BLUE], 1);
    assert_eq!(s.execute("links.check", &json!({})).unwrap()["links"][0]["status"], "modified");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED), "shows the page as it read it");
    let u = s.execute("links.update", &json!({})).unwrap();
    assert_eq!(u["updated"], json!([id.0]), "{u}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    assert_eq!(s.execute("links.check", &json!({})).unwrap()["modified"], 0);
    // Relinked to another PDF, it shows that file's page.
    let other = dir.file("other.pdf");
    pdf_source(&other, "pdf", &[RED], 2);
    let r = s.execute("links.relink", &json!({"ids": [id.0], "path": other})).unwrap();
    assert_eq!(r["relinked"], json!([id.0]), "{r}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    // A file it can't show is refused.
    let notes = dir.file("notes.txt");
    write(&notes, b"not a page");
    let e = s.execute("links.relink", &json!({"ids": [id.0], "path": notes})).unwrap_err().to_string();
    assert!(e.contains("isn't a VectorCraft document, a PDF or a PDF-compatible .ai file"), "{e}");
    assert_eq!(placed(&s, id).link.path, other);
}

#[test]
fn a_linked_pdf_page_outputs_as_vectors_after_the_document_reopens() {
    let dir = Folder::new("placed-pdf-outputs");
    let src = dir.file("flyer.pdf");
    pdf_source(&src, "pdf", &[RED], 3);
    let mut s = session();
    let id = place(&mut s, &src);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    open(&mut s, &doc_path);
    let key = placed(&s, id).key;
    assert!(s.doc().unwrap().doc.images[&key].is_proxy(), "opened with the preview only");
    // Output reads the file again: the page's paths, not the preview.
    let pdf = s.execute("document.serialize", &json!({"format": "pdf"})).unwrap();
    assert_eq!(pdf["warnings"], json!([]), "{}", pdf["warnings"]);
    let (images, paths) = pdf_contents(&decode(&pdf));
    assert_eq!(images, 0, "no image in the PDF");
    assert!(paths > 0);
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    assert!(!svg["text"].as_str().unwrap().contains("<image"), "vectors");
    // Include Linked Files keeps the PDF itself.
    let full = file_json(&decode(&s.execute("document.serialize", &json!({"format": "vectorcraft", "includeLinked": true})).unwrap()));
    assert_eq!((full["images"][&key]["proxy"].clone(), full["images"][&key]["mime"].as_str()), (Value::Null, Some("application/pdf")));
}

/// A data set gives a placed PDF the page and box it shows already when it names the same file, also by
/// another name, and
/// the first page in the crop box when it names another one.
#[test]
fn a_data_set_keeps_the_page_and_box_of_the_same_pdf_only() {
    use vectorcraft_doc::PageBox;
    let dir = Folder::new("data-set-pdf");
    let (flyer, other) = (dir.file("flyer.pdf"), dir.file("other.pdf"));
    pdf_source(&flyer, "pdf", &[RED, BLUE], 4);
    pdf_source(&other, "pdf", &[RED], 4);
    let alias = dir.file("alias.pdf");
    std::fs::hard_link(&flyer, &alias).unwrap();
    let mut s = session();
    let r = s.execute("file.place", &json!({"path": flyer, "page": 2, "crop": "media", "at": [200, 150]})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    s.execute("variable.define", &json!({"name": "Page", "kind": "image"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Page", "ids": [id.0]})).unwrap();
    for (name, path, page, page_box, color) in
        [("Same", &flyer, 2, PageBox::Media, BLUE), ("Alias", &alias, 2, PageBox::Media, BLUE), ("Other", &other, 1, PageBox::Crop, RED)]
    {
        s.execute("dataset.new", &json!({"name": name, "values": {"Page": path}})).unwrap();
        let r = s.execute("dataset.select", &json!({"name": name})).unwrap();
        assert_eq!(r["applied"], json!(1), "{r}");
        let p = placed(&s, id);
        assert_eq!((&p.link.path, p.link.page, p.page_box, p.bounding), (path, Some(page), page_box, false), "{name}");
        assert!(near(centre_colour(&s.doc().unwrap().doc), color), "{name}");
    }
}

#[test]
fn saving_and_reopening_keeps_a_linked_pdf_pages_number_and_box() {
    let dir = Folder::new("placed-pdf-reopen");
    let src = dir.file("flyer.pdf");
    pdf_source(&src, "pdf", &[RED, BLUE], 4);
    settle(&src);
    let mut s = session();
    let r = s.execute("file.place", &json!({"path": src, "page": 2, "crop": "media", "at": [200, 150]})).unwrap();
    assert_eq!(r["linked"], true, "{r}");
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let before = placed(&s, id);
    assert_eq!((before.link.page, before.page_box), (Some(2), vectorcraft_doc::PageBox::Media), "{before:?}");
    assert!(before.link.modified.is_some(), "{before:?}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE), "page 2");
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    let saved = file_json(&std::fs::read(&doc_path).unwrap());
    let kind = &saved["document"]["layers"][0]["kind"]["children"][0]["kind"];
    assert_eq!((kind["type"].as_str(), kind["page_box"].as_str(), kind["link"]["page"].as_u64()), (Some("placeddocument"), Some("media"), Some(2)));
    let r = open(&mut s, &doc_path);
    assert_eq!((r["missingLinks"].clone(), r["modifiedLinks"].clone()), (json!([]), json!([])), "{r}");
    let mut reopened = placed(&s, id);
    assert_eq!(reopened.link.relative.take().as_deref(), Some("flyer.pdf"), "written on save");
    assert_eq!(reopened, before);
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    // Read again from the file, it shows the same page and box.
    pdf_source(&src, "pdf", &[RED, RED], 5);
    s.execute("links.update", &json!({})).unwrap();
    let after = placed(&s, id);
    assert_eq!((after.link.page, after.page_box), (Some(2), vectorcraft_doc::PageBox::Media));
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

/// A placed PDF page in a `.ai` file's editing data is a placed document of the page and box the
/// dictionary after it names. Its file missing, it shows the preview the file keeps, in the same
/// place. Its file found in the folder kept relative to the document, it shows that page.
#[test]
fn a_pdf_page_placed_in_an_ai_files_editing_data_opens_as_a_placed_document() {
    use vectorcraft_testkit::ai;
    let dir = Folder::new("placed-pdf-in-ai");
    let place = "%AI5_BeginPlace\n%%FileType: 1\n[0.1 0 0 -0.1 20 80] 0 0 600 600 4 4 0\n(/no/such/folder/src/flyer.pdf)`\n\
         %%IncludeFile:/no/such/folder/src/flyer.pdf\n%AI17_Begin_Content_if_version_gt:24 12\n%AI28_BeginPlacedRelativePath\n(src/)\n\
         %AI28_EndPlacedRelativePath\n%AI17_Alternate_Content\n%AI17_End_Versioned_Content\n%AI26_BeginPlacedObjectPreview\n\
         2 1 8 32 17 \x7f\x0a\x0a\x73\x7f\x0a\x0a\x73\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n\
         %_/ArtDictionary :\n%_2 /Int (AI11 PlacedPDFPageIndex) ,\n%_4 /Int (AI11 PlacedPDFCropTo) ,\n%_;\n%_\n";
    let doc_path = dir.file("poster.ai");
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", place));
    // The page draws what the half-covering preview draws over white.
    write(&doc_path, &ai::ai(data.as_bytes(), "0.54 0.54 0.95 rg 20 20 60 60 re f"));
    let shown = |s: &Session| {
        let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, true);
        let [r, g, b, _] = img.pixel(50, 50);
        [r, g, b]
    };
    let one = |s: &Session| {
        let mut found = vec![];
        s.doc().unwrap().doc.visit_placed(|n, p| found.push((n.id, p.clone())));
        let [(id, p)] = &found[..] else { panic!("one placed document: {found:?}") };
        (*id, p.clone(), s.doc().unwrap().doc.images[&p.key].is_proxy())
    };
    let mut s = session();

    let r = open(&mut s, &doc_path);
    assert_eq!(r["missingLinks"][0]["name"].as_str(), Some("flyer.pdf"), "{r}");
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("low-resolution preview")), "{r}");
    let (id, p, proxy) = one(&s);
    assert!(proxy, "the preview");
    assert_eq!((p.link.page, p.page_box, p.bounding), (Some(2), vectorcraft_doc::PageBox::Media, false));
    assert_eq!(p.link.relative.as_deref(), Some("src/flyer.pdf"));
    let place = bounds(&s, id);
    assert!((place.x0 - 20.0).abs() < 0.01 && (place.width() - 60.0).abs() < 0.01 && (place.height() - 60.0).abs() < 0.01, "{place:?}");
    assert!(near(shown(&s), [138, 138, 243]), "the preview shows: {:?}", shown(&s));

    pdf_source(&dir.file("src/flyer.pdf"), "pdf", &[BLUE, RED], 0);
    let r = open(&mut s, &doc_path);
    assert_eq!((r["missingLinks"].clone(), r["modifiedLinks"].clone()), (json!([]), json!([])), "{r}");
    assert!(!r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("low-resolution preview")), "{r}");
    let (id, p, proxy) = one(&s);
    assert!(!proxy, "the file's bytes, not the preview");
    assert_eq!((p.link.page, p.page_box, p.bounding), (Some(2), vectorcraft_doc::PageBox::Media, false));
    assert!(p.link.hash.is_some() && p.link.size.is_some(), "{:?}", p.link);
    assert_eq!(bounds(&s, id), place, "the same place");
    assert!(near(shown(&s), RED), "page 2 of the file shows: {:?}", shown(&s));
}

#[test]
fn printing_recovers_a_never_read_pdf_at_its_original_path() {
    let dir = Folder::new("print-never-read-pdf");
    let original = dir.file("original/flyer.pdf");
    let alternate = dir.file("flyer.pdf");
    let imported = dir.file("poster.ai");
    placed_preview_source(&imported, &original, true);
    let mut s = session();
    open(&mut s, &imported);

    pdf_source(&alternate, "pdf", &[RED], 0);
    let reply = s.execute("file.print", &json!({})).unwrap();
    assert!(reply["warnings"].to_string().contains("placed document output as its preview"));
    pdf_source(&original, "pdf", &[BLUE], 0);
    let reply = s.execute("file.print", &json!({})).unwrap();
    assert!(!reply["warnings"].to_string().contains("placed document output as its preview"));
    let (images, paths) = pdf_contents(&decode(&reply));
    assert!(images == 0 && paths > 0, "expected vector art, got {images} images and {paths} paths");
    let preflight = s.execute("document.preflight", &json!({ "output": "print" })).unwrap();
    let findings = preflight["findings"].as_array().unwrap();
    assert!(!findings.iter().any(|finding| finding["code"] == "modifiedLink"), "{preflight}");
}

#[test]
fn printing_a_recovered_placement_recovers_a_never_read_raster_at_its_original_path() {
    let dir = Folder::new("print-never-read-raster");
    let original = dir.file("original/photo.png");
    let alternate = dir.file("photo.png");
    let imported = dir.file("poster.ai");
    placed_preview_source(&imported, &original, false);
    let bytes = std::fs::read(&imported).unwrap();
    let mut s = session();
    let id = place(&mut s, &imported);
    let saved = dir.file("parent.vectorcraft");
    save(&mut s, &saved);
    std::fs::remove_file(&imported).unwrap();
    open(&mut s, &saved);
    assert!(s.doc().unwrap().doc.images[&placed(&s, id).key].is_proxy());

    write(&imported, &bytes);
    let pixels = crate::tests_links::png(600, 300, RED);
    write(&alternate, &pixels);
    let (full_size, warnings) = print_image_resolution(&mut s);
    assert!(!full_size);
    assert!(warnings.contains("linked image output as its preview"), "{warnings}");
    write(&original, &pixels);
    let (full_size, warnings) = print_image_resolution(&mut s);
    assert!(full_size, "{warnings}");
    assert!(!warnings.contains("linked image output as its preview"), "{warnings}");
}

#[test]
fn print_preflight_reports_fonts_in_recovered_art() {
    let dir = Folder::new("preflight-recovered-font");
    let original = dir.file("original.vectorcraft");
    let alternate = dir.file("alternate.vectorcraft");
    let saved = dir.file("parent.vectorcraft");
    let font = "Unavailable Press Fixture Face";
    let mut child = session();
    child.execute("text.create", &json!({"x": 10, "y": 25, "text": "Ink", "font": font})).unwrap();
    save(&mut child, &original);
    let bytes = std::fs::read(&original).unwrap();
    write(&alternate, &bytes);

    let mut s = session();
    let owner = place(&mut s, &original);
    let hidden = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    place(&mut s, &alternate);
    s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    save(&mut s, &saved);
    std::fs::remove_file(&original).unwrap();
    std::fs::remove_file(&alternate).unwrap();
    open(&mut s, &saved);

    let params = json!({"output": "print"});
    let before = s.execute("document.preflight", &params).unwrap();
    assert!(before["outputWarnings"].to_string().contains("placed document output as its preview"));
    write(&alternate, &bytes);
    let after = s.execute("document.preflight", &params).unwrap();
    assert!(
        after["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| { f["code"] == "missingFont" && f["name"].as_str().is_some_and(|name| name.contains(font)) && f["ids"] == json!([owner.0]) }),
        "{after}"
    );
}

/// The objects that the Production Preflight of `output` lists for the missing font `font`, if any.
fn missing_font_owners(s: &mut Session, output: &str, font: &str) -> Option<Value> {
    let report = s.execute("document.preflight", &json!({"output": output})).unwrap();
    let named = |f: &&Value| f["code"] == "missingFont" && f["name"].as_str().is_some_and(|name| name.contains(font));
    report["findings"].as_array().unwrap().iter().find(named).map(|f| f["ids"].clone())
}

/// A session with one 100×50 artboard and a text object in `font`.
fn type_in_font(font: &str) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 25, "text": "Ink", "font": font})).unwrap()["id"].as_u64().unwrap();
    (s, NodeId(id))
}

/// Preflight checks the type of a file placed in a brush's art, of which the document stores only
/// the preview, where its caller may read the file. A caller that may not read it gets no finding
/// for that type, also while the file's art is cached for another caller.
#[test]
fn preflight_checks_a_file_in_brush_art_only_where_the_caller_may_read_it() {
    let dir = Folder::new("preflight-brush-file");
    let other = Folder::new("preflight-brush-file-other");
    let src = dir.file("stamp.vectorcraft");
    let font = "Unavailable Brush File Fixture Face";
    let (mut child, _) = type_in_font(font);
    save(&mut child, &src);

    let mut s = session();
    let id = place(&mut s, &src);
    let p = placed(&s, id);
    s.execute("brush.new", &json!({"type": "scatter", "name": "Stamps", "ids": [id.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    let line = s.execute("shape.line", &json!({"x1": 20, "y1": 150, "x2": 380, "y2": 150})).unwrap()["id"].clone();
    s.execute("brush.apply", &json!({"name": "Stamps", "ids": [line]})).unwrap();
    // As a document saved with previews opens.
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        assert!(!d.has_placed(), "only the brush holds it");
        let blob = d.images.get_mut(&p.key).unwrap();
        blob.bytes = blob.proxy.clone().unwrap();
    }

    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&other.0], &[]).unwrap().unwrap();
    for output in ["pdf", "screen", "print"] {
        // The file holds no images; a read of the preview holds one.
        assert!(vectorcraft_doc::placed_document::read_cached(&p).is_some_and(|read| read.doc.images.is_empty()), "{output}: the file is cached");
        let refused = vectorcraft_engine::file_access::confine(Some(&roots), || missing_font_owners(&mut s, output, font));
        assert_eq!(refused, None, "{output}: the caller may not read the file");
        assert_eq!(missing_font_owners(&mut s, output, font), Some(json!([line])), "{output}: the caller may read the file");
    }
}

/// Preflight checks the type that a placed file's own brushes draw along its strokes.
#[test]
fn preflight_checks_the_type_in_a_placed_files_brushes() {
    use std::sync::Arc;
    let dir = Folder::new("preflight-placed-file-brush");
    let src = dir.file("border.vectorcraft");
    let font = "Unavailable Placed Brush Fixture Face";
    let (mut child, text) = type_in_font(font);
    let text = child.doc().unwrap().doc.node(text).unwrap().clone();
    child.execute("edit.clear", &json!({"ids": [text.id.0]})).unwrap();
    let tile = Node::path(vectorcraft_doc::NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 10.0)), look(BLUE));
    let art = Node::group(vectorcraft_doc::NodeId(901), vec![Arc::new(tile), Arc::new(text)]);
    let scatter = vectorcraft_brush::Scatter { art, ..Default::default() };
    vectorcraft_brush::store(
        Arc::make_mut(&mut child.doc_mut().unwrap().doc),
        &[vectorcraft_brush::Brush { name: "Fixture Border".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) }],
    );
    let line = child.execute("shape.line", &json!({"x1": 5, "y1": 25, "x2": 95, "y2": 25})).unwrap()["id"].clone();
    child.execute("brush.apply", &json!({"name": "Fixture Border", "ids": [line]})).unwrap();
    save(&mut child, &src);

    let mut s = session();
    let id = place(&mut s, &src);
    for output in ["pdf", "screen", "print"] {
        assert_eq!(missing_font_owners(&mut s, output, font), Some(json!([id.0])), "{output}");
    }
}

#[test]
fn printing_a_recovered_placement_verifies_svg_imported_rasters() {
    let dir = Folder::new("print-svg-raster");
    let raster = dir.file("photo.png");
    let svg = dir.file("art.svg");
    let child = dir.file("child.vectorcraft");
    let parent = dir.file("parent.vectorcraft");
    let original = crate::tests_links::png(600, 300, RED);
    write(&raster, &original);
    write(
        &svg,
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
            <image href="photo.png" width="200" height="100"/>
        </svg>"#,
    );
    let mut source = session();
    open(&mut source, &svg);
    save(&mut source, &child);
    let child_bytes = std::fs::read(&child).unwrap();

    let mut s = session();
    let id = place(&mut s, &child);
    save(&mut s, &parent);
    std::fs::remove_file(&child).unwrap();
    open(&mut s, &parent);
    assert!(s.doc().unwrap().doc.images[&placed(&s, id).key].is_proxy());

    write(&child, &child_bytes);
    write(&raster, &crate::tests_links::png(600, 300, BLUE));
    let (full_size, warnings) = print_image_resolution(&mut s);
    assert!(!full_size);
    assert!(warnings.contains("linked image output as its preview"), "{warnings}");

    write(&raster, &original);
    let (full_size, warnings) = print_image_resolution(&mut s);
    assert!(full_size, "{warnings}");
    assert!(!warnings.contains("linked image output as its preview"), "{warnings}");
}

#[test]
fn print_preview_lists_ink_from_a_placement_recovered_through_an_excluded_layer() {
    let dir = Folder::new("preview-recovered-spot");
    let src = dir.file("spot.vectorcraft");
    let alternate = dir.file("copy.vectorcraft");
    let saved = dir.file("parent.vectorcraft");
    let ink = "Recovered Spot";
    let color = Color::cmyk(0.0, 0.6, 0.8, 0.1);
    let swatch = vectorcraft_color::Swatch { name: ink.into(), paint: Paint::solid(color), global: true, spot: true };
    let paint = Paint::Solid { color, swatch: Some(ink.into()), tint: 1.0 };
    strips_source(&src, &[swatch], &[paint], 1.0);
    let source = std::fs::read(&src).unwrap();
    write(&alternate, &source);

    let mut s = session();
    let id = place(&mut s, &src);
    let hidden = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    let copy = place(&mut s, &alternate);
    s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    // Keep the spot definition only in the placed file.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.retain(|swatch| swatch.name != ink);
    save(&mut s, &saved);
    for path in [&src, &alternate] {
        std::fs::remove_file(path).unwrap();
    }
    open(&mut s, &saved);

    let key = placed(&s, id).key;
    assert_eq!(key, placed(&s, copy).key);
    assert!(s.doc().unwrap().doc.images[&key].is_proxy());
    assert!(s.doc().unwrap().doc.swatch(ink).is_none());

    let params = json!({"settings": {"output": {"mode": "separations"}}});
    let without_source = s.execute("file.print", &params).unwrap();
    write(&alternate, &source);
    let printed = s.execute("file.print", &params).unwrap();
    assert!(!printed["warnings"].to_string().contains("output as its preview"), "{}", printed["warnings"]);
    assert!(printed["pages"].as_u64().unwrap() > without_source["pages"].as_u64().unwrap(), "the recovered ink adds a plate to the print job");
    let plates = s.execute("color.plates", &json!({})).unwrap();
    assert_eq!(plates["plates"][4]["name"], ink, "Separations Preview finds the ink through the other placement: {plates}");
    let preview = s.execute("print.preview", &params).unwrap();
    assert!(preview["sheets"].as_array().unwrap().iter().any(|sheet| sheet["ink"] == ink), "{}", preview["inks"]);
    assert_eq!(preview["pages"], printed["pages"]);
    assert!(s.doc().unwrap().doc.images[&key].is_proxy());
}

fn print_image_resolution(s: &mut Session) -> (bool, String) {
    let reply = s.execute("file.print", &json!({})).unwrap();
    let output = vectorcraft_pdf::import(&decode(&reply)).unwrap();
    let mut full_size = false;
    output.visit_images(|_, image| full_size |= image.width > vectorcraft_doc::links::PROXY_SIZE);
    (full_size, reply["warnings"].to_string())
}

/// A `.ai` saved without PDF compatibility (its page only text) that places itself as a page is
/// read once inside itself: the copy inside keeps its link as stored, and the file opens.
#[test]
fn an_ai_file_that_places_itself_opens() {
    use vectorcraft_testkit::ai;
    let dir = Folder::new("ai-places-itself");
    let doc_path = dir.file("poster.ai");
    let at = doc_path.replace('\\', "/");
    let place = format!(
        "%AI5_BeginPlace\n%%FileType: 1\n[0.1 0 0 -0.1 20 80] 0 0 600 600 4 4 0\n({at})`\n%%IncludeFile:{at}\n%AI26_BeginPlacedObjectPreview\n\
         2 1 8 32 17 \x7f\x0a\x0a\x73\x7f\x0a\x0a\x73\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n\
         %_/ArtDictionary :\n%_1 /Int (AI11 PlacedPDFPageIndex) ,\n%_4 /Int (AI11 PlacedPDFCropTo) ,\n%_;\n%_\n"
    );
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &format!("0 g\n{}f\n{place}", ai::rect(120.0, 20.0, 180.0, 80.0))));
    write(&doc_path, &ai::ai(data.as_bytes(), "BT /F1 12 Tf 10 50 Td (Saved without its PDF part) Tj ET"));
    let mut s = session();
    let r = open(&mut s, &doc_path);
    let mut found = vec![];
    s.doc().unwrap().doc.visit_placed(|_, p| found.push(p.link.path.replace('\\', "/")));
    assert_eq!(found, [at], "{r}");
}

/// A placed EPS file whose bytes a `.ai` file's editing data includes (between `%%BeginDocument:`
/// and `%%EndDocument`) opens as a placed document of those bytes: it draws its art with its file
/// missing, and its file found unchanged is neither missing nor modified. A native save keeps the
/// bytes, so the copy reopens and draws without the file.
#[test]
fn a_placed_eps_file_included_in_an_ai_files_editing_data_draws_without_its_file() {
    use vectorcraft_testkit::ai;
    let dir = Folder::new("placed-eps-in-ai");
    // The file draws red and the page blue, so each check shows which one drew.
    let eps = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 60 60\n%%EndComments\n1 0 0 setrgbcolor\n0 0 60 60 rectfill\n%%EOF\n";
    let (red, blue) = ([255, 0, 0], [0, 0, 255]);
    let place = format!(
        "%AI5_BeginPlace\n%%FileType: 0\n[1 0 0 1 20 20] 0 0 60 60 4 4 0\n(/no/such/folder/src/shape.eps)`\n\
         %%BeginDocument: /no/such/folder/src/shape.eps\n{eps}\n%%EndDocument\n%AI17_Begin_Content_if_version_gt:24 12\n\
         %AI28_BeginPlacedRelativePath\n(src/)\n%AI28_EndPlacedRelativePath\n%AI17_Alternate_Content\n%AI17_End_Versioned_Content\n~\n%AI5_EndPlace\n"
    );
    let doc_path = dir.file("poster.ai");
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", &place));
    write(&doc_path, &ai::ai(data.as_bytes(), "0 0 1 rg 20 20 60 60 re f"));
    let shown = |s: &Session| {
        let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, true);
        let [r, g, b, _] = img.pixel(50, 50);
        [r, g, b]
    };
    let one = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let mut found = vec![];
        d.visit_placed(|n, p| found.push((n.id, p.clone())));
        let [(id, p)] = &found[..] else { panic!("one placed document: {found:?}") };
        (*id, p.clone(), d.images[&p.key].clone())
    };
    let mut s = session();

    let r = open(&mut s, &doc_path);
    assert_eq!(r["missingLinks"][0]["name"].as_str(), Some("shape.eps"), "{r}");
    let (id, p, blob) = one(&s);
    assert_eq!((blob.bytes.as_slice(), blob.mime.as_str()), (eps.as_bytes(), "application/postscript"));
    assert_eq!(p.link.relative.as_deref(), Some("src/shape.eps"));
    let at = bounds(&s, id);
    assert!((at.x0 - 20.0).abs() < 0.01 && (at.y0 - 20.0).abs() < 0.01 && (at.width() - 60.0).abs() < 0.01, "{at:?}");
    assert!(near(shown(&s), red), "its art draws: {:?}", shown(&s));

    write(&dir.file("src/shape.eps"), eps.as_bytes());
    let r = open(&mut s, &doc_path);
    assert_eq!((r["missingLinks"].clone(), r["modifiedLinks"].clone()), (json!([]), json!([])), "{r}");
    assert!(near(shown(&s), red));

    let copy = dir.file("copy.vectorcraft");
    save(&mut s, &copy);
    std::fs::remove_file(dir.file("src/shape.eps")).unwrap();
    open(&mut s, &copy);
    let (_, _, blob) = one(&s);
    assert_eq!(blob.bytes.as_slice(), eps.as_bytes(), "the bytes are saved");
    assert!(near(shown(&s), red), "and draw: {:?}", shown(&s));

    // A file named as PostScript of another kind, or with a name that doesn't say, draws the same.
    for name in ["shape.ps", "shape", "shape.dat"] {
        let named = place.replace("shape.eps", name);
        write(&doc_path, &ai::ai(ai::editing_data(200.0, 100.0, &ai::layer("Art", &named)).as_bytes(), "0 0 1 rg 20 20 60 60 re f"));
        open(&mut s, &doc_path);
        let (_, p, blob) = one(&s);
        assert_eq!((p.link.name(), blob.mime.as_str()), (name, "application/postscript"));
        assert!(near(shown(&s), red), "{name} draws: {:?}", shown(&s));
    }

    // Bytes that can't be read leave the placed file unread: the file is read from its PDF part,
    // and the object comes in as what the page draws there.
    let broken = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 60 60\n%%EndComments\n0 0 60 60 nosuchoperator\n%%EOF\n";
    write(&doc_path, &ai::ai(ai::editing_data(200.0, 100.0, &ai::layer("Art", &place.replace(eps, broken))).as_bytes(), "0 0 1 rg 20 20 60 60 re f"));
    let r = open(&mut s, &doc_path);
    assert!(near(shown(&s), blue), "the page's art: {:?} {r}", shown(&s));
}

/// A legacy-format file (version 7 specification §16) placing an EPS file whose bytes it includes,
/// which is such a file in turn, 300 deep: it opens, reading a bounded number of them.
#[test]
fn placed_eps_files_included_300_deep_open() {
    let dir = Folder::new("placed-eps-300-deep");
    let path = dir.file("deep.eps");
    write(&path, vectorcraft_testkit::ai::nested_included_eps(300).as_bytes());
    let placed = vectorcraft_testkit::with_stack(2 << 20, || {
        let mut s = session();
        open(&mut s, &path);
        let mut placed = 0;
        s.doc().unwrap().doc.visit_placed(|_, _| placed += 1);
        placed
    });
    assert_eq!(placed, 1);
}

#[test]
fn a_pdf_compatible_ai_file_places_linked_like_a_pdf() {
    let dir = Folder::new("placed-ai-linked");
    let src = dir.file("badge.ai");
    pdf_source(&src, "ai", &[RED], 0);
    let mut s = session();
    let id = place(&mut s, &src);
    assert_eq!(placed(&s, id).link.path, src);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    let row = &s.execute("links.list", &json!({})).unwrap()["links"][0];
    assert_eq!(row["format"], "PDF-compatible .ai", "{row}");
    pdf_source(&src, "ai", &[BLUE], 1);
    let u = s.execute("links.update", &json!({})).unwrap();
    assert_eq!(u["updated"], json!([id.0]), "{u}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    let (images, _) = pdf_contents(&decode(&s.execute("document.serialize", &json!({"format": "pdf"})).unwrap()));
    assert_eq!(images, 0);
}

#[test]
fn an_ai_saved_without_pdf_compatibility_places_the_requested_artboard() {
    let dir = Folder::new("placed-ai-editing-only");
    let path = dir.file("badge.ai");
    let mut d = pdf_artwork(&[RED, BLUE], 0);
    // Even a PDF envelope that paints a background lacks the actual artwork.
    d.artboards[1].color = Some(Color::rgb8(255, 255, 255));
    write(&path, &cmd::fileio::encode_all(&d, "ai", &json!({"pdfCompatible": false})).unwrap().files[0].1);
    for link in [false, true] {
        let mut s = session();
        let r = s.execute("file.place", &json!({"path": path, "link": link, "page": 2, "at": [200, 150]})).unwrap();
        assert_eq!(r["linked"], link, "{r}");
        assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE), "place must show the second artboard with link={link}");
        if link {
            let id = NodeId(r["ids"][0].as_u64().unwrap());
            assert_eq!(placed(&s, id).link.page, Some(2));
            s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
            assert!(!s.doc().unwrap().doc.has_placed());
            assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE), "embedding keeps the artboard's appearance");
        }
    }
}

#[test]
fn placed_editing_art_keeps_only_the_selected_artboards_fill() {
    let dir = Folder::new("placed-editing-artboard-fill");
    for format in ["ai", "vectorcraft", "eps"] {
        for filled in [true, false] {
            let mut d = Document::new(100.0, 50.0);
            d.artboards[0].color = Some(Color::rgb8(255, 0, 0));
            // Overlapping boards expose a fill accidentally taken from an unselected board.
            let mut second = d.artboards[0].clone();
            second.id = 2;
            second.color = filled.then(|| Color::rgb8(BLUE[0], BLUE[1], BLUE[2]));
            d.artboards.push(second);
            let layer = d.layers[0].id;
            let id = d.alloc_id();
            d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(40.0, 15.0, 60.0, 35.0)), look(RED))).unwrap();
            let path = dir.file(&format!("fill-{filled}.{format}"));
            let options = if format == "ai" { json!({"pdfCompatible": false}) } else { json!({}) };
            write(&path, &cmd::fileio::encode_all(&d, format, &options).unwrap().files[0].1);
            for link in [false, true] {
                for crop in ["crop", "bounding"] {
                    let mut s = session();
                    let params = json!({"path": path, "link": link, "page": 2, "crop": crop, "at": [200, 150]});
                    let r = s.execute("file.place", &params).unwrap();
                    let id = NodeId(r["ids"][0].as_u64().unwrap());
                    let check = |s: &Session| {
                        let image = vectorcraft_render::Renderer::new().render_region(
                            &s.doc().unwrap().doc,
                            Rect::new(150.0, 125.0, 250.0, 175.0),
                            1.0,
                            false,
                        );
                        let pixel = image.pixel(5, 5);
                        if filled {
                            assert!(near([pixel[0], pixel[1], pixel[2]], BLUE) && pixel[3] == 255, "{params}: {pixel:?}");
                        } else {
                            assert_eq!(pixel[3], 0, "{params}: no fill stays transparent");
                        }
                        let pixel = image.pixel(50, 25);
                        assert!(near([pixel[0], pixel[1], pixel[2]], RED), "{params}: artwork stays above the fill");
                    };
                    check(&s);
                    if link {
                        s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
                        check(&s);
                    }
                    let before = s.doc().unwrap().doc.layers.clone();
                    let error = s.execute("file.place", &json!({"path": path, "link": link, "page": 3})).unwrap_err();
                    assert!(error.to_string().contains("page 3"), "{error}");
                    assert_eq!(s.doc().unwrap().doc.layers, before, "a missing page leaves the document unchanged");
                }
            }
        }
    }
}

#[test]
fn an_ai_saved_without_pdf_compatibility_cannot_open_as_linked_pdf_pages() {
    let dir = Folder::new("open-ai-editing-only-as-pdf-pages");
    let path = dir.file("badge.ai");
    let d = pdf_artwork(&[RED], 0);
    write(&path, &cmd::fileio::encode_all(&d, "ai", &json!({"pdfCompatible": false})).unwrap().files[0].1);
    let mut s = Session::new();
    let error = s.execute("document.open", &json!({"path": path, "linkPages": true})).unwrap_err();
    assert!(error.to_string().contains("isn't a PDF or a PDF-compatible .ai file"), "{error}");
    assert!(s.documents().is_empty());
}

#[test]
fn an_editing_only_ai_places_continued_paragraphs_where_the_source_draws_them() {
    let dir = Folder::new("placed-ai-threaded-type");
    let path = dir.file("threaded.ai");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame of this story. ".repeat(4);
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "leftIndent": 0, "firstLineIndent": 24})).unwrap();
    let source = &s.doc().unwrap().doc;
    let frame = Rect::new(190.0, 0.0, 360.0, 90.0);
    let expected = vectorcraft_render::Renderer::new().render_region(source, frame, 1.0, false);
    assert!(expected.pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0), "the reference frame draws text");
    write(&path, &cmd::fileio::encode_all(source, "ai", &json!({"pdfCompatible": false})).unwrap().files[0].1);

    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    s.execute("file.place", &json!({"path": path, "link": true, "at": [300, 150]})).unwrap();
    let placed = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, frame, 1.0, false);
    assert!(placed.pixels == expected.pixels, "the placed view preserves the continuation frame's rendering");
}

#[test]
fn a_blank_pdf_compatible_ai_page_stays_blank_and_keeps_its_frame() {
    let dir = Folder::new("placed-ai-blank-page");
    let path = dir.file("blank.ai");
    let mut d = pdf_artwork(&[RED, BLUE], 0);
    let old = d.layers[0].children().unwrap()[1].id;
    d.remove(old).unwrap();
    write(&path, &cmd::fileio::encode_all(&d, "ai", &json!({"pdfCompatible": true})).unwrap().files[0].1);
    let mut s = session();
    let r = s.execute("file.place", &json!({"path": path, "link": true, "page": 2, "at": [200, 150]})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    assert_eq!(bounds(&s, id), Rect::new(150.0, 125.0, 250.0, 175.0));
    let region = Rect::new(199.0, 149.0, 201.0, 151.0);
    let image = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, false);
    assert_eq!(image.pixel(1, 1)[3], 0);
}

#[test]
fn an_ai_with_a_stale_editing_copy_places_its_pdf_page() {
    let dir = Folder::new("placed-ai-stale-editing-data");
    let path = dir.file("stale.ai");
    let d = pdf_artwork(&[RED], 0);
    let mut bytes = cmd::fileio::encode_all(&d, "ai", &json!({"pdfCompatible": false})).unwrap().files.remove(0).1;
    // Invalidate the seal without moving the PDF objects or changing any of the page bytes.
    let seal = b"(VectorCraft editing data; active artboard 0; page hash ";
    let index = bytes.windows(seal.len()).position(|w| w == seal).unwrap() + seal.len();
    bytes[index] = if bytes[index] == b'f' { b'0' } else { b'f' };
    write(&path, &bytes);
    let mut s = session();
    place(&mut s, &path);
    let region = Rect::new(199.0, 149.0, 201.0, 151.0);
    let image = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, false);
    assert_eq!(image.pixel(1, 1)[3], 0, "a changed seal cannot restore the old artwork");
}

/// An EPS file written by hand at `path`: a 100×50 bounding box holding a 40×20 rectangle of `rgb`
/// from (20, 10), and `extra` comment lines (which change the file's size).
fn eps_source(path: &str, rgb: [u8; 3], extra: usize) {
    let [r, g, b] = rgb.map(|c| c as f64 / 255.0);
    let mut ps = format!(
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 50\n%%EndComments\n{r} {g} {b} setrgbcolor\nnewpath 20 10 moveto 60 10 lineto 60 30 lineto 20 30 lineto closepath fill\n"
    );
    for i in 0..extra {
        ps.push_str(&format!("% line {i}\n"));
    }
    ps.push_str("showpage\n%%EOF\n");
    write(path, ps.as_bytes());
}

/// An EPS file at `path` written by VectorCraft's EPS export: a 100×50 artboard filled with `rgb`
/// (`extra` more rectangles change the file's size).
fn exported_eps(path: &str, rgb: [u8; 3], extra: usize) {
    let mut d = Document::new(100.0, 50.0);
    let layer = d.layers[0].id;
    for _ in 0..=extra {
        let id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(rgb))).unwrap();
    }
    write(path, &cmd::fileio::encode_all(&d, "eps", &json!({})).unwrap().files[0].1);
}

/// The kinds of `n` and everything inside it, in order.
fn kinds(n: &Node) -> Vec<&'static str> {
    let mut k = vec![];
    n.walk(&mut |c| k.push(c.kind_label()));
    k
}

#[test]
fn with_link_an_eps_file_places_linked_framed_as_without_link() {
    let dir = Folder::new("placed-eps-linked");
    let src = dir.file("badge.eps");
    eps_source(&src, RED, 0);
    let mut s = session();
    let embedded = |s: &mut Session, crop: &str| {
        let r = s.execute("file.place", &json!({"path": src, "link": false, "crop": crop, "at": [200, 150]})).unwrap();
        assert_eq!(r["linked"], false, "{r}");
        let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
        s.execute("edit.undo", &json!({})).unwrap();
        n
    };
    let copy = embedded(&mut s, "crop");
    let id = place(&mut s, &src);
    let p = placed(&s, id);
    assert_eq!((p.link.path.as_str(), p.link.page, p.bounding), (src.as_str(), Some(1), false), "{p:?}");
    assert!((p.width - 100.0).abs() < 1e-6 && (p.height - 50.0).abs() < 1e-6, "{p:?}");
    assert_eq!(Some(bounds(&s, id)), copy.geometric_bounds(), "the bounding box, as without Link");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    let row = &s.execute("links.list", &json!({})).unwrap()["links"][0];
    assert_eq!((row["format"].as_str(), row["document"].as_bool(), row["status"].as_str()), (Some("EPS"), Some(true), Some("ok")), "{row}");
    assert_eq!(s.doc().unwrap().doc.images[&p.key].mime, "application/postscript");
    // Break Link gives the group placing it without Link gives.
    let r = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(r["embedded"], json!([id.0]), "{r}");
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert_eq!((kinds(&n), n.geometric_bounds()), (kinds(&copy), copy.geometric_bounds()));
    assert!(!s.doc().unwrap().doc.has_placed() && near(centre_colour(&s.doc().unwrap().doc), RED));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    // Bounding Box: the art's bounds, as without Link.
    let copy = embedded(&mut s, "bounding");
    let r = s.execute("file.place", &json!({"path": src, "crop": "bounding", "at": [200, 150]})).unwrap();
    assert_eq!(r["linked"], true, "{r}");
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let p = placed(&s, id);
    assert!(p.bounding && (p.width - 40.0).abs() < 1e-6 && (p.height - 20.0).abs() < 1e-6, "{p:?}");
    assert_eq!(Some(bounds(&s, id)), copy.geometric_bounds());
    // Object › Expand gives it too (the placed object is selected).
    let r = s.execute("object.expand", &json!({})).unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert_eq!((kinds(&n), n.geometric_bounds()), (kinds(&copy), copy.geometric_bounds()), "{r}");
    // Placed from its bytes, it is embedded.
    let data = vectorcraft_format::base64_encode(&std::fs::read(&src).unwrap());
    let r = s.execute("file.place", &json!({"name": "badge.eps", "dataBase64": data})).unwrap();
    assert_eq!(r["linked"], false, "{r}");
}

#[test]
fn a_changed_eps_file_is_modified_and_update_links_reads_it_again() {
    let dir = Folder::new("placed-eps-update");
    let src = dir.file("flyer.eps");
    exported_eps(&src, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    exported_eps(&src, BLUE, 1);
    assert_eq!(s.execute("links.check", &json!({})).unwrap()["links"][0]["status"], "modified");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED), "shows the file as it read it");
    let u = s.execute("links.update", &json!({})).unwrap();
    assert_eq!(u["updated"], json!([id.0]), "{u}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    assert_eq!(s.execute("links.check", &json!({})).unwrap()["modified"], 0);
    // Relinked to another EPS file, it shows that file's art.
    let other = dir.file("other.eps");
    eps_source(&other, RED, 0);
    let r = s.execute("links.relink", &json!({"ids": [id.0], "path": other})).unwrap();
    assert_eq!(r["relinked"], json!([id.0]), "{r}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    // A file it can't show is refused.
    let notes = dir.file("notes.txt");
    write(&notes, b"not a page");
    let e = s.execute("links.relink", &json!({"ids": [id.0], "path": notes})).unwrap_err().to_string();
    assert!(e.contains("isn't a VectorCraft document"), "{e}");
    assert_eq!(placed(&s, id).link.path, other);
    // Its file replaced by one that isn't PostScript: updating keeps the art it shows.
    write(&other, b"not a page");
    let _ = s.execute("links.update", &json!({}));
    assert_eq!(placed(&s, id).link.path, other);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
}

#[test]
fn a_linked_eps_file_outputs_as_vectors_and_shows_its_preview_without_its_file() {
    let dir = Folder::new("placed-eps-outputs");
    let src = dir.file("seal.eps");
    // Content of its own: files read are cached by content, and this one is removed.
    eps_source(&src, RED, 3);
    let bytes = std::fs::read(&src).unwrap();
    let mut s = session();
    let id = place(&mut s, &src);
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    // Without its file: missing, shown and output as its preview, and not embedded.
    std::fs::remove_file(&src).unwrap();
    open(&mut s, &doc_path);
    let key = placed(&s, id).key;
    assert!(s.doc().unwrap().doc.images[&key].is_proxy(), "opened with the preview only");
    let row = &s.execute("links.list", &json!({})).unwrap()["links"][0];
    assert_eq!((row["format"].as_str(), row["status"].as_str()), (Some("EPS"), Some("missing")), "{row}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED), "the preview");
    let pdf = s.execute("document.serialize", &json!({"format": "pdf"})).unwrap();
    assert!(pdf["warnings"].to_string().contains("1 placed document output as its preview"), "{}", pdf["warnings"]);
    let r = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    assert_eq!((r["embedded"].clone(), r["missing"].clone()), (json!([]), json!([id.0])), "{r}");
    assert!(s.doc().unwrap().doc.has_placed());
    // The file back: output reads it again, its paths and not the preview.
    write(&src, &bytes);
    assert_eq!(s.execute("links.check", &json!({})).unwrap()["links"][0]["status"], "ok");
    let pdf = s.execute("document.serialize", &json!({"format": "pdf"})).unwrap();
    assert_eq!(pdf["warnings"], json!([]), "{}", pdf["warnings"]);
    let (images, paths) = pdf_contents(&decode(&pdf));
    assert_eq!(images, 0, "no image in the PDF");
    assert!(paths > 0);
    // Include Linked Files keeps the EPS file itself.
    let full = file_json(&decode(&s.execute("document.serialize", &json!({"format": "vectorcraft", "includeLinked": true})).unwrap()));
    assert_eq!((full["images"][&key]["proxy"].clone(), full["images"][&key]["mime"].as_str()), (Value::Null, Some("application/postscript")));
}

#[test]
fn a_postscript_ai_file_places_linked_like_an_eps_file() {
    let dir = Folder::new("placed-ps-ai-linked");
    let src = dir.file("badge.ai");
    eps_source(&src, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    assert_eq!(placed(&s, id).link.path, src);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    let row = &s.execute("links.list", &json!({})).unwrap()["links"][0];
    assert_eq!(row["format"], "PostScript", "{row}");
    eps_source(&src, BLUE, 5);
    let u = s.execute("links.update", &json!({})).unwrap();
    assert_eq!(u["updated"], json!([id.0]), "{u}");
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE));
    // Saved with its preview only and reopened without its file, it is still listed as PostScript.
    let bytes = std::fs::read(&src).unwrap();
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(&src).unwrap();
    open(&mut s, &doc_path);
    assert!(s.doc().unwrap().doc.images[&placed(&s, id).key].is_proxy(), "opened with the preview only");
    let row = &s.execute("links.list", &json!({})).unwrap()["links"][0];
    assert_eq!((row["format"].as_str(), row["status"].as_str()), (Some("PostScript"), Some("missing")), "{row}");
    write(&src, &bytes);
    // The same bytes named .eps are read as an EPS file: a file of their own, not the .ai's art.
    let eps = dir.file("badge.eps");
    write(&eps, &std::fs::read(&src).unwrap());
    let other = place(&mut s, &eps);
    assert_ne!(placed(&s, other).key, placed(&s, id).key);
}

#[test]
fn a_placed_document_inside_a_placed_document_outputs_from_its_own_file() {
    let dir = Folder::new("placed-nested");
    let (logo, card) = (dir.file("logo.vectorcraft"), dir.file("card.vectorcraft"));
    source(&logo, 100.0, 50.0, RED, 0);
    // The card places the logo, and is saved with the logo's preview only.
    let mut s = session();
    place(&mut s, &logo);
    save(&mut s, &card);
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    place(&mut s, &card);
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    // The logo inside is read from its file: vectors, not its preview.
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    let text = svg["text"].as_str().unwrap();
    assert!(!text.contains("<image"), "the logo's file, not its preview: {text}");
    assert_eq!(pdf_contents(&decode(&s.execute("document.serialize", &json!({"format": "pdf"})).unwrap())).0, 0);
}

#[test]
fn a_canceled_pdf_link_update_leaves_the_placed_document_unchanged() {
    use vectorcraft_doc::cancel::{self, CancelToken};

    let dir = Folder::new("placed-canceled-pdf-update");
    let pdf = dir.file("logo.pdf");
    pdf_source(&pdf, "pdf", &[RED], 0);
    let mut s = session();
    let id = place(&mut s, &pdf);
    let before = placed(&s, id);
    pdf_source(&pdf, "pdf", &[BLUE], 1);

    let token = CancelToken::new();
    token.cancel();
    let result = cancel::scope(&token, None, || s.execute("links.update", &json!({"ids": [id.0]})));
    assert!(matches!(result, Err(EngineError::Cancelled)), "{result:?}");
    let after = placed(&s, id);
    assert_eq!(after.link.hash, before.link.hash);
    assert_eq!(after.key, before.key);
}

#[test]
fn documents_that_place_each_other_dont_loop() {
    let dir = Folder::new("placed-loop");
    let (a, b) = (dir.file("a.vectorcraft"), dir.file("b.vectorcraft"));
    source(&a, 100.0, 50.0, RED, 0);
    // B places A; A then places B.
    let mut s = session();
    place(&mut s, &a);
    save(&mut s, &b);
    s.execute("document.open", &json!({"path": a})).unwrap();
    place(&mut s, &b);
    save(&mut s, &a);
    s.execute("document.open", &json!({"path": b})).unwrap();
    let u = s.execute("links.update", &json!({})).unwrap();
    assert_eq!(u["updated"].as_array().map(Vec::len), Some(1), "{u}");
    // Drawn and output a few levels deep, then their previews.
    assert!(near(centre_colour(&s.doc().unwrap().doc), RED));
    for format in ["svg", "pdf", "png"] {
        s.execute("document.serialize", &json!({"format": format})).unwrap();
    }
}

/// Two placed pages relinked, one call each, to a file that has only one of them: the file is read
/// ahead for both calls, and only the call for the page it lacks fails.
#[test]
fn a_page_missing_from_a_file_read_ahead_fails_only_its_own_relink() {
    let dir = Folder::new("placed-relink-ahead-pages");
    let (two, one) = (dir.file("two.ai"), dir.file("one.ai"));
    for (path, art) in [(&two, pdf_artwork(&[RED, BLUE], 0)), (&one, pdf_artwork(&[BLUE], 0))] {
        write(path, &cmd::fileio::encode_all(&art, "ai", &json!({"pdfCompatible": true})).unwrap().files[0].1);
    }
    let mut s = session();
    let ids = [1, 2].map(|page| {
        let r = s.execute("file.place", &json!({"path": two, "link": true, "page": page, "at": [200, 150]})).unwrap();
        r["ids"][0].as_u64().unwrap()
    });
    let calls = ids.map(|id| json!({"ids": [id], "path": one}));
    let read = s.prepare_relink(&calls).unwrap().read().unwrap();
    s.hand_in_relink(Some(read));
    assert_eq!(s.execute("links.relink", &calls[0]).unwrap()["relinked"], json!([ids[0]]));
    let e = s.execute("links.relink", &calls[1]).unwrap_err().to_string();
    assert!(e.contains("page 2"), "{e}");
}

#[test]
fn a_relink_uses_the_page_read_ahead_after_the_missing_page_object_is_deleted() {
    let dir = Folder::new("placed-relink-ahead-page-left");
    let (two, one) = (dir.file("two.ai"), dir.file("one.ai"));
    for (path, art) in [(&two, pdf_artwork(&[RED, BLUE], 0)), (&one, pdf_artwork(&[BLUE], 0))] {
        write(path, &cmd::fileio::encode_all(&art, "ai", &json!({"pdfCompatible": true})).unwrap().files[0].1);
    }
    let mut s = session();
    let ids = [1, 2].map(|page| {
        let r = s.execute("file.place", &json!({"path": two, "link": true, "page": page, "at": [200, 150]})).unwrap();
        r["ids"][0].as_u64().unwrap()
    });
    let job = s.prepare_relink(&[json!({"ids": ids, "path": one})]).unwrap();
    let call = job.calls()[0].clone();
    let read = job.read().unwrap();
    s.execute("edit.clear", &json!({"ids": [ids[1]]})).unwrap();
    std::fs::remove_file(&one).unwrap();
    s.hand_in_relink(Some(read));
    let left = s.relink_left(&call, &Default::default()).unwrap();
    assert_eq!(s.execute("links.relink", &left).unwrap()["relinked"], json!([ids[0]]));
    let p = placed(&s, NodeId(ids[0]));
    assert_eq!((p.link.path.as_str(), p.link.page), (one.as_str(), Some(1)));
}

/// A file that could not be opened ahead of a relink is not opened again for the objects that are left,
/// which show fewer pages than those it was prepared for.
#[test]
fn a_file_that_could_not_be_opened_ahead_fails_the_relink_of_the_pages_left() {
    let dir = Folder::new("placed-relink-ahead-unopened");
    let (two, one) = (dir.file("two.ai"), dir.file("one.ai"));
    let ai = |pages: &[[u8; 3]]| cmd::fileio::encode_all(&pdf_artwork(pages, 0), "ai", &json!({"pdfCompatible": true})).unwrap().files.remove(0).1;
    write(&two, &ai(&[RED, BLUE]));
    let mut s = session();
    let ids = [1, 2].map(|page| {
        let r = s.execute("file.place", &json!({"path": two, "link": true, "page": page, "at": [200, 150]})).unwrap();
        r["ids"][0].as_u64().unwrap()
    });
    let job = s.prepare_relink(&[json!({"ids": ids, "path": one})]).unwrap();
    let call = job.calls()[0].clone();
    let read = job.read().unwrap();
    write(&one, &ai(&[BLUE]));
    s.execute("edit.clear", &json!({"ids": [ids[1]]})).unwrap();
    s.hand_in_relink(Some(read));
    let left = s.relink_left(&call, &Default::default()).unwrap();
    let e = s.execute("links.relink", &left).unwrap_err().to_string();
    assert!(e.contains("one.ai"), "{e}");
    assert_eq!(placed(&s, NodeId(ids[0])).link.path, two);
    s.hand_in_relink(None);
    assert_eq!(s.execute("links.relink", &left).unwrap()["relinked"], json!([ids[0]]));
}

#[test]
fn what_cant_be_placed_linked_is_an_error() {
    let dir = Folder::new("placed-errors");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let place = |s: &mut Session, p: Value| s.execute("file.place", &p).unwrap_err().to_string();
    let e = place(&mut s, json!({"path": src, "page": 2}));
    assert!(e.contains("page 2") && e.contains("1 artboard"), "{e}");
    let e = place(&mut s, json!({"path": src, "crop": "art"}));
    assert!(e.contains("crop"), "{e}");
    let empty = dir.file("empty.vectorcraft");
    write(&empty, &vectorcraft_format::save_file(&Document::new(100.0, 50.0)));
    let e = place(&mut s, json!({"path": empty, "crop": "bounding"}));
    assert!(e.contains("no art to place"), "{e}");
    // Junk params are errors, not crashes.
    for v in [json!(null), json!(true), json!(-1), json!(1e308), json!("x"), json!([1, 2]), json!({"a": {"b": []}})] {
        for k in ["link", "page", "crop", "at", "rect"] {
            let _ = s.execute("file.place", &json!({"path": src, k: v}));
        }
    }
}

/// A document at `path` with type whose ruby is too much to lay out, in the art of its symbol (or,
/// for `pattern`, its pattern, and for `brush` and `symbol line`, its scatter brush) `Label`. It
/// shows that art, except for `unused`; for `hidden` the type in the art is hidden, and for `symbol
/// line` the line with the brush is in a symbol.
fn ruby_source(path: &str, holder: &str) {
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::{CharStyle, PatternDef, RubySpan, Symbol, TextObject, pattern::pattern_paint};

    // More pieces of readings over four lines than a layout sets.
    let mut text = TextObject::point(craft_geom::Point::new(10.0, 12.0), "A\nB\nC\nD", CharStyle::default());
    text.ruby = vec![RubySpan::new(0, 7, "abcd"); 18];
    assert!(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text).ruby_omitted);

    let mut d = Document::new(100.0, 60.0);
    d.title = format!("placed ruby {holder}");
    let mut label = Node::new(vectorcraft_doc::NodeId(900), NodeKind::Text(Box::new(text)));
    label.visible = holder != "hidden";
    let back = Node::path(vectorcraft_doc::NodeId(901), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0)), look(BLUE));
    let art = Arc::new(Node::group(vectorcraft_doc::NodeId(902), vec![Arc::new(back), Arc::new(label)]));
    // A line along the middle, with room for one copy of the art.
    let mut brushed = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    brushed.stroke_mut().unwrap().brush = Some("Label".into());
    let ends = [craft_geom::Point::new(0.0, 30.0), craft_geom::Point::new(100.0, 30.0)];
    let line = |id| Node::path(id, shapes::line(ends[0], ends[1]), brushed.clone());
    let id = d.alloc_id();
    let instance = |symbol: &str| Node::new(id, NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY });
    let shown = match holder {
        "symbol" | "hidden" => instance("Label"),
        "brush" => line(id),
        "symbol line" => {
            d.symbols.push(Symbol { dynamic: false, name: "Line".into(), art: Arc::new(line(vectorcraft_doc::NodeId(903))) });
            instance("Line")
        }
        _ => {
            let paint = if holder == "pattern" { pattern_paint("Label") } else { Paint::solid(Color::WHITE) };
            Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0)), Appearance::basic(paint, Paint::None, 0.0))
        }
    };
    match holder {
        "pattern" => d.patterns.push(PatternDef::new("Label", vec![art])),
        "brush" | "symbol line" => {
            let kind = BrushKind::Scatter(Scatter { art: (*art).clone(), ..Default::default() });
            vectorcraft_brush::store(&mut d, &[Brush { name: "Label".into(), kind }]);
        }
        _ => d.symbols.push(Symbol { dynamic: false, name: "Label".into(), art }),
    }
    d.insert(Some(d.layers[0].id), 0, shown).unwrap();
    write(path, &vectorcraft_format::save_file(&d));
}

/// Object `id` gets an effect that the exports draw as an image.
fn radial_blur(s: &mut Session, id: NodeId) {
    let blur = json!({"ids": [id.0], "item": null, "effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}});
    s.execute("effect.apply", &blur).unwrap();
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    assert!(svg["text"].as_str().unwrap().contains("<image"));
}

/// SVG, PDF and EPS exports of `s` say `reported` times that ruby was left out.
fn assert_ruby_reported(s: &mut Session, reported: usize, case: &str) {
    for format in ["svg", "pdf", "eps"] {
        let v = s.execute("document.export", &json!({"format": format})).unwrap();
        let ruby = v["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("Ruby readings were omitted")).count();
        assert_eq!(ruby, reported, "{case}, {format}: {}", v["warnings"]);
    }
}

/// Ruby that is too much to lay out, in a symbol or a pattern of a placed file, is reported once by
/// the exports that draw it, also when an effect turns the placed document into an image. Hidden
/// type and a symbol that the file doesn't show are not reported.
#[test]
fn exports_report_ruby_left_out_in_a_placed_documents_symbols_and_patterns() {
    let dir = Folder::new("placed-symbol-ruby");
    for (holder, reported) in [("symbol", 1), ("pattern", 1), ("hidden", 0), ("unused", 0)] {
        let src = dir.file(&format!("{holder}.vectorcraft"));
        ruby_source(&src, holder);
        let mut s = session();
        let id = place(&mut s, &src);
        assert_ruby_reported(&mut s, reported, holder);
        radial_blur(&mut s, id);
        assert_ruby_reported(&mut s, reported, &format!("{holder} as an image"));
    }
}

/// The same for a scatter brush of the placed file, on a line of its layers or of its symbol, when
/// an effect turns the placed document into an image and the document that shows it stores no
/// brushes.
#[test]
fn exports_report_ruby_left_out_in_a_placed_documents_own_brush() {
    let dir = Folder::new("placed-own-brush-ruby");
    for holder in ["brush", "symbol line"] {
        let src = dir.file(&format!("{holder}.vectorcraft"));
        ruby_source(&src, holder);
        let mut s = session();
        let id = place(&mut s, &src);
        assert!(!s.doc().unwrap().doc.unknown.contains_key(vectorcraft_brush::DOC_KEY), "{holder}");
        radial_blur(&mut s, id);
        assert_ruby_reported(&mut s, 1, holder);
    }
}

/// A placed file that only a scatter brush holds counts too, with no placed file on the layers and
/// beside another one there.
#[test]
fn exports_report_ruby_left_out_in_a_placed_document_in_a_brush() {
    let dir = Folder::new("placed-brush-ruby");
    let (label, plain) = (dir.file("label.vectorcraft"), dir.file("plain.vectorcraft"));
    ruby_source(&label, "symbol");
    source(&plain, 40.0, 40.0, RED, 0);
    let mut s = session();
    let id = place(&mut s, &label);
    s.execute("brush.new", &json!({"type": "scatter", "name": "Labels", "ids": [id.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    let line = s.execute("shape.line", &json!({"x1": 100, "y1": 150, "x2": 300, "y2": 150})).unwrap()["id"].as_u64().unwrap();
    s.execute("brush.apply", &json!({"name": "Labels", "ids": [line]})).unwrap();
    radial_blur(&mut s, NodeId(line));
    assert!(!s.doc().unwrap().doc.has_placed());
    assert_ruby_reported(&mut s, 1, "brush alone");
    place(&mut s, &plain);
    assert_ruby_reported(&mut s, 1, "brush beside a placed file");
}

#[test]
fn a_placed_documents_resources_stay_its_own() {
    let dir = Folder::new("placed-symbols");
    let src = dir.file("badge.vectorcraft");
    star_source(&src, "star");
    let mut s = session();
    parent_star(&mut s);
    place(&mut s, &src);
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE), "the file's own Star");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.symbols.len(), 1, "nothing joins the document");
    let prefix = vectorcraft_doc::placed_document::RESOURCE_PREFIX;
    assert!(doc.images.keys().all(|k| !k.starts_with(prefix)));
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    assert!(!svg["text"].as_str().unwrap().contains("<image"));
    // Nor its saves.
    let saved = String::from_utf8(decode(&s.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap())).unwrap();
    assert!(!saved.contains(prefix), "{saved}");
    // Saved for older apps: the art and its resources, as plain objects.
    let old = vectorcraft_format::load(&decode(&s.execute("document.serialize", &json!({"format": "vectorcraft", "version": 2})).unwrap())).unwrap();
    assert!(!old.has_placed());
    assert!(near(centre_colour(&old), BLUE));
}

/// The art of a placed document saved for any older version keeps its symbol, pattern and image when
/// that file is opened and saved again, for the current version and for an older one.
#[test]
fn saved_for_older_apps_the_placed_art_keeps_its_resources_in_later_saves() {
    use vectorcraft_doc::{ImageBlob, ImageObject, PatternDef, Symbol};

    const GREEN: [u8; 3] = [0, 160, 0];
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let strip = |id: u64, x0: f64, x1: f64, look: Appearance| Node::path(NodeId(id), shapes::rectangle(Rect::new(x0, 0.0, x1, 50.0)), look);
    // Three strips: a symbol, an image and a pattern.
    let mut d = Document::new(100.0, 50.0);
    d.symbols.push(Symbol { dynamic: false, name: "Star".into(), art: Arc::new(strip(900, 0.0, 30.0, look(RED))) });
    d.images.insert("photo".into(), ImageBlob::new("image/png", crate::tests_links::png(30, 50, GREEN)));
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(strip(901, 0.0, 10.0, look(BLUE)))]));
    let star = Node::new(NodeId(500), NodeKind::SymbolInstance { symbol: "Star".into(), xf: craft_geom::Affine::IDENTITY });
    let photo = ImageObject {
        key: "photo".into(),
        width: 30,
        height: 50,
        xf: craft_geom::Affine::translate((30.0, 0.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let photo = Node::new(NodeId(501), NodeKind::Image(Box::new(photo)));
    let mut patterned = look(BLUE);
    patterned.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
    let layer = d.layers[0].id;
    for (i, n) in [star, photo, strip(502, 60.0, 100.0, patterned)].into_iter().enumerate() {
        d.insert(Some(layer), i, n).unwrap();
    }
    d.raise_next_id(1000);
    let dir = Folder::new("placed-older-saved-again");
    let src = dir.file("strips.vectorcraft");
    write(&src, &vectorcraft_format::save_file(&d));

    let mut s = session();
    place(&mut s, &src);

    // The names of the symbols, patterns and images that placed art brought.
    let resources = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let brought = |names: Vec<&str>| -> Vec<String> {
            let prefix = vectorcraft_doc::placed_document::RESOURCE_PREFIX;
            names.into_iter().filter(|name| name.starts_with(prefix)).map(str::to_owned).collect()
        };
        [
            brought(doc.symbols.iter().map(|s| s.name.as_str()).collect()),
            brought(doc.patterns.iter().map(|p| p.name.as_str()).collect()),
            brought(doc.images.keys().map(String::as_str).collect()),
        ]
    };
    for old in vectorcraft_format::MIN_VERSION..vectorcraft_format::PLACED_SINCE {
        let older = dir.file(&format!("older-{old}.vectorcraft"));
        s.execute("file.saveCopy", &json!({"path": older, "version": old})).unwrap();
        let mut reopened = session();
        open(&mut reopened, &older);
        assert!(!reopened.doc().unwrap().doc.has_placed());
        let names = resources(&reopened);
        assert_eq!(names.each_ref().map(Vec::len), [1, 1, 1], "saved for version {old}: {names:?}");
        let shown = picture(&reopened);
        // The placement covers (150, 125) to (250, 175).
        for (x, want) in [(165, RED), (195, GREEN), (235, BLUE)] {
            let got = picture_at(&shown, x, 150);
            assert!(near(got, want), "saved for version {old}, at {x}: {got:?}");
        }
        for version in [vectorcraft_format::version_for(&reopened.doc().unwrap().doc), old] {
            let again = dir.file(&format!("again-{old}-{version}.vectorcraft"));
            reopened.execute("file.saveCopy", &json!({"path": again, "version": version})).unwrap();
            let mut later = session();
            open(&mut later, &again);
            assert_eq!(resources(&later), names, "saved for version {old}, then for {version}");
            assert!(picture(&later) == shown, "saved for version {old}, then for {version}: the art shows as before");
        }
    }
}

/// A file placed in a document that has the resources of an earlier placement of it, from a save for
/// an older version, is saved with its own symbol, also after the document's was edited.
#[test]
fn a_file_placed_again_after_a_save_for_older_apps_is_saved_with_its_own_symbol() {
    let dir = Folder::new("placed-older-placed-again");
    let (src, older) = (dir.file("star.vectorcraft"), dir.file("older.vectorcraft"));
    star_source(&src, "star");
    let mut s = session();
    // The saved art keeps its ids: keep the document's apart from the file's.
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).raise_next_id(5000);
    place(&mut s, &src);
    let old = vectorcraft_format::PLACED_SINCE - 1;
    s.execute("file.saveCopy", &json!({"path": older, "version": old})).unwrap();

    open(&mut s, &older);
    let symbols = &mut Arc::make_mut(&mut s.doc_mut().unwrap().doc).symbols;
    assert_eq!(symbols.len(), 1);
    let own = symbols[0].name.clone();
    symbols[0].art = Arc::new(rect(901, 0.0, 100.0, look(RED)));
    let id = place(&mut s, &src);
    assert_eq!(own, format!("{}{}/Star", vectorcraft_doc::placed_document::RESOURCE_PREFIX, placed(&s, id).key));

    // The second placement covers the first.
    assert!(near(centre_colour(&s.doc().unwrap().doc), BLUE), "the canvas draws the file");
    let saved = decode(&s.execute("document.serialize", &json!({"format": "vectorcraft", "version": old})).unwrap());
    let mut saved = vectorcraft_format::load(&saved).unwrap();
    assert!(!saved.has_placed());
    assert!(near(centre_colour(&saved), BLUE), "the art of the second placement");
    let names: Vec<&str> = saved.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(names[0], own);
    // Without it, the first shows the document's edited symbol.
    let layer = saved.layers[0].id;
    let top = saved.node(layer).unwrap().children().unwrap().last().unwrap().id;
    saved.remove(top).unwrap();
    assert!(near(centre_colour(&saved), RED), "the art of the first placement");
}

/// Checks that every stored object of the active document has an id of its own, then sets the
/// opacity of object `id`, the last one in the first layer, by its id.
fn fade_last_object(s: &mut Session, id: u64) {
    let doc = &s.doc().unwrap().doc;
    let mut seen = std::collections::HashSet::new();
    doc.visit_stored(|n, _| assert!(n.id.0 != 0 && seen.insert(n.id), "{:?} repeats or is missing", n.id));
    assert_eq!(doc.layers[0].children().unwrap().last().unwrap().id.0, id);
    s.execute("object.setProps", &json!({"ids": [id], "opacity": 50})).unwrap();
    let last = s.doc().unwrap().doc.layers[0].children().unwrap().last().unwrap().clone();
    assert_eq!((last.id.0, last.opacity), (id, 0.5), "the command reaches the document's object");
}

/// A document saved for an older version with placed art behind an object whose id the placed file
/// uses too opens with ids that name one object each, so a command by id changes that object.
#[test]
fn saved_for_older_apps_every_object_has_an_id_of_its_own() {
    let dir = Folder::new("placed-older-ids");
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let id = Arc::make_mut(&mut s.doc_mut().unwrap().doc).alloc_id();
    let mut file = Document::new(100.0, 50.0);
    let in_file = file.layers[0].id;
    // An object with the id, and one with the id that the first placed document takes.
    file.insert(Some(in_file), 0, rect(id.0, 0.0, 50.0, look(RED))).unwrap();
    file.insert(Some(in_file), 1, rect(id.0 + 1, 50.0, 100.0, look(RED))).unwrap();
    let src = dir.file("two.vectorcraft");
    write(&src, &vectorcraft_format::save_file(&file));
    place(&mut s, &src);
    place(&mut s, &src);
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).insert(Some(layer), 2, rect(id.0, 0.0, 50.0, look(BLUE))).unwrap();
    let older = dir.file("older.vectorcraft");
    s.execute("file.saveCopy", &json!({"path": older, "version": vectorcraft_format::PLACED_SINCE - 1})).unwrap();
    open(&mut s, &older);
    assert!(!s.doc().unwrap().doc.has_placed());
    fade_last_object(&mut s, id.0);
}

/// A ruler guide of a document saved for an older version keeps its id when an object of the placed
/// file has it too.
#[test]
fn saved_for_older_apps_a_ruler_guide_keeps_its_id() {
    let dir = Folder::new("placed-older-guide-id");
    let mut s = session();
    s.execute("guide.add", &json!({"vertical": true, "pos": 150})).unwrap();
    let guide = |s: &Session| {
        let guides = s.doc().unwrap().doc.ruler_guides();
        assert_eq!(guides.len(), 1);
        (guides[0].id.unwrap(), guides[0].pos)
    };
    let before = guide(&s);
    let mut file = Document::new(100.0, 50.0);
    let in_file = file.layers[0].id;
    file.insert(Some(in_file), 0, rect(before.0.0, 0.0, 100.0, look(RED))).unwrap();
    let src = dir.file("one.vectorcraft");
    write(&src, &vectorcraft_format::save_file(&file));
    place(&mut s, &src);
    let older = dir.file("older.vectorcraft");
    s.execute("file.saveCopy", &json!({"path": older, "version": vectorcraft_format::PLACED_SINCE - 1})).unwrap();
    open(&mut s, &older);
    let doc = &s.doc().unwrap().doc;
    assert!(!doc.has_placed());
    let mut seen = std::collections::HashSet::new();
    doc.visit_stored(|n, _| assert!(n.id.0 != 0 && seen.insert(n.id), "{:?} repeats or is missing", n.id));
    assert_eq!(guide(&s), before);
}

/// A file that already holds placed art with the ids of its file opens with ids that name one
/// object each, and the document's own object keeps its id.
#[test]
fn a_file_with_repeated_ids_in_its_groups_opens_with_ids_of_their_own() {
    let dir = Folder::new("placed-older-repeated-ids");
    let mut d = Document::new(100.0, 50.0);
    let art = vec![Arc::new(rect(30, 0.0, 50.0, look(RED))), Arc::new(rect(0, 50.0, 100.0, look(RED)))];
    let group = Arc::new(Node::group(NodeId(20), vec![Arc::new(Node::group(NodeId(20), art))]));
    *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![group, Arc::new(rect(30, 0.0, 50.0, look(BLUE)))];
    d.raise_next_id(40);
    let path = dir.file("saved.vectorcraft");
    write(&path, &vectorcraft_format::save_file(&d));
    let mut s = session();
    open(&mut s, &path);
    fade_last_object(&mut s, 30);
}

/// Editing a swatch of the document in a file saved for an older version leaves the color of placed
/// art whose own file has another swatch of that name.
#[test]
fn saved_for_older_apps_placed_colors_do_not_follow_the_documents_swatch() {
    let ink = |c: [u8; 3]| Paint::Solid { color: Color::rgb8(c[0], c[1], c[2]), swatch: Some("Ink".into()), tint: 1.0 };
    let swatch =
        |c: [u8; 3]| vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb8(c[0], c[1], c[2])), global: true, spot: false };
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut d = Document::new(100.0, 50.0);
    d.swatches.push(swatch(RED));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, rect(500, 0.0, 100.0, Appearance::basic(ink(RED), Paint::None, 0.0))).unwrap();
    d.raise_next_id(1000);
    let dir = Folder::new("placed-older-swatches");
    let src = dir.file("strip.vectorcraft");
    write(&src, &vectorcraft_format::save_file(&d));

    let mut s = session();
    let host = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    // Keep the document's ids apart from the file's.
    host.raise_next_id(5000);
    host.swatches.push(swatch(BLUE));
    let layer = host.layers[0].id;
    // Above the placed strip, which covers (150, 125) to (250, 175).
    host.insert(Some(layer), 0, rect(4000, 0.0, 100.0, Appearance::basic(ink(BLUE), Paint::None, 0.0))).unwrap();
    place(&mut s, &src);
    let older = dir.file("older.vectorcraft");
    s.execute("file.saveCopy", &json!({"path": older, "version": vectorcraft_format::PLACED_SINCE - 1})).unwrap();

    open(&mut s, &older);
    assert!(!s.doc().unwrap().doc.has_placed());
    s.execute("swatch.edit", &json!({"name": "Ink", "color": "#00a000"})).unwrap();
    let shown = picture(&s);
    for (x, y, want) in [(200, 150, RED), (50, 25, [0, 160, 0])] {
        let got = picture_at(&shown, x, y);
        assert!(near(got, want), "at {x}, {y}: {got:?}");
    }
}

#[test]
fn break_link_gives_the_editable_copy_placing_without_link_gives() {
    let dir = Folder::new("placed-break");
    let src = dir.file("badge.vectorcraft");
    star_source(&src, "break");
    let mut s = session();
    parent_star(&mut s);
    // The copy placing without Link gives.
    let r = s.execute("file.place", &json!({"path": src, "link": false, "at": [200, 150]})).unwrap();
    let copy = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    s.execute("edit.undo", &json!({})).unwrap();
    let id = place(&mut s, &src);
    let r = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(r["embedded"], json!([id.0]), "{r}");
    let doc = &s.doc().unwrap().doc;
    let n = doc.node(id).unwrap();
    assert!(!doc.has_placed() && n.kind_label() == "Clip Group", "{}", n.kind_label());
    assert_eq!((n.name.as_deref(), n.geometric_bounds()), (copy.name.as_deref(), copy.geometric_bounds()));
    let kinds = |n: &Node| {
        let mut k = vec![];
        n.walk(&mut |c| k.push(c.kind_label()));
        k
    };
    assert_eq!(kinds(n), kinds(&copy));
    assert!(near(centre_colour(doc), BLUE), "the art as it showed");
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.len(), 2, "the file's Star joined, renamed: {names:?}");
    assert_eq!(s.execute("links.list", &json!({})).unwrap()["links"], json!([]));
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Embed");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.has_placed());
    // A file that can't be read stays linked.
    std::fs::remove_file(&src).unwrap();
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    open(&mut s, &doc_path);
    let r = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    assert_eq!((r["embedded"].clone(), r["missing"].clone()), (json!([]), json!([id.0])), "{r}");
}

#[test]
fn expand_turns_a_placed_document_into_editable_art_with_its_resources() {
    let dir = Folder::new("placed-expand");
    let src = dir.file("badge.vectorcraft");
    star_source(&src, "star");
    let mut s = session();
    parent_star(&mut s);
    let id = place(&mut s, &src);
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    let before = bounds(&s, id);
    s.execute("object.expand", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let n = doc.node(id).unwrap();
    assert!(n.is_container() && !doc.has_placed(), "{:?}", n.kind_label());
    let after = n.geometric_bounds().unwrap();
    assert!((after.width() - before.width()).abs() < 0.5 && (after.height() - before.height()).abs() < 0.5, "{after:?} vs {before:?}");
    assert!(near(centre_colour(doc), BLUE));
    let saved = vectorcraft_format::save_file(doc);
    assert!(near(centre_colour(&vectorcraft_format::load(&saved).unwrap()), BLUE), "saved with its resources");
    let info = s.execute("object.expand.info", &json!({})).unwrap();
    assert_eq!(info["object"], false, "nothing left to expand: {info}");
}

/// Expand also expands a placed document in the art of a selected symbol instance, in the same
/// command.
#[test]
fn expand_expands_a_placed_document_in_a_symbol_instances_art() {
    let dir = Folder::new("placed-expand-symbol");
    let src = dir.file("badge.vectorcraft");
    star_source(&src, "star");
    let mut s = session();
    let id = place(&mut s, &src);
    s.select(|_, sel| sel.set([id])).unwrap();
    let inst = NodeId(s.execute("symbol.new", &json!({"name": "Badge"})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.expand", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let mut placed = 0;
    doc.node(inst).unwrap().walk(&mut |c| placed += usize::from(matches!(c.kind, NodeKind::PlacedDocument(_))));
    assert_eq!(placed, 0, "the placed document in the art is expanded");
}

/// Expand Envelope on an envelope around a placed document brings what the art shows into the
/// document: the pattern, the image, the symbol in an opacity mask, the brush and the swatch,
/// under free names where the document has others of those names, as one undo step.
#[test]
fn expanding_an_envelope_brings_in_the_resources_of_a_placed_document() {
    use vectorcraft_color::Swatch;
    use vectorcraft_doc::{AppearanceItem, ImageBlob, ImageObject, OpacityMask, PatternDef, Symbol};

    const GREEN: [u8; 3] = [0, 160, 0];
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let spot = |name: &str, [r, g, b]: [u8; 3]| Swatch { name: name.into(), paint: Paint::solid(Color::rgb8(r, g, b)), global: true, spot: true };
    let tile = |id: u64, c: [u8; 3]| PatternDef::new("Tile", vec![Arc::new(rect(id, 0.0, 200.0, look(c)))]);
    let nib = |i: usize| vectorcraft_brush::Brush { name: "Nib".into(), ..vectorcraft_brush::defaults()[i].clone() };
    let give = |d: &mut Document, brush: usize| {
        let mut brushes = vectorcraft_brush::library(d);
        brushes.push(nib(brush));
        vectorcraft_brush::store(d, &brushes);
    };

    // Four strips: a brushed one linked to swatches, one of a pattern, an image, and a path in an
    // unlinked opacity mask of a symbol instance.
    let mut d = Document::new(100.0, 50.0);
    d.swatches.extend([spot("Ink", RED), spot("Plate", RED)]);
    d.patterns.push(tile(800, BLUE));
    d.symbols.push(Symbol { dynamic: false, name: "Star".into(), art: Arc::new(rect(900, 75.0, 100.0, look([255; 3]))) });
    give(&mut d, 0);
    let linked = |name: &str| Paint::Solid { color: Color::rgb8(RED[0], RED[1], RED[2]), swatch: Some(name.into()), tint: 1.0 };
    let mut brushed = Appearance::basic(linked("Ink"), linked("Plate"), 1.0);
    for item in &mut brushed.items {
        if let AppearanceItem::Stroke(stroke) = item {
            stroke.brush = Some("Nib".into());
        }
    }
    let mut patterned = look(BLUE);
    patterned.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
    let bytes = crate::tests_links::png(25, 50, GREEN);
    let image = ImageObject {
        key: "photo".into(),
        width: 25,
        height: 50,
        xf: craft_geom::Affine::translate((50.0, 0.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    d.images.insert("photo".into(), ImageBlob::new("image/png", bytes));
    let mut masked = rect(4, 75.0, 100.0, look(BLUE));
    let star = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Star".into(), xf: craft_geom::Affine::IDENTITY });
    // The mask's groups have the ids of the document's first objects: its layer and the placed object.
    let groups = (6..40).chain(1..5).map(|id| Arc::new(Node::group(NodeId(id), vec![])));
    let mut mask = OpacityMask::new(Node::group(NodeId(40), std::iter::once(Arc::new(star)).chain(groups).collect()), true);
    mask.linked = false;
    masked.extras_mut().mask = Some(Box::new(mask));
    let layer = d.layers[0].id;
    let art = [rect(1, 0.0, 25.0, brushed), rect(2, 25.0, 50.0, patterned), Node::new(NodeId(3), NodeKind::Image(Box::new(image))), masked];
    for (i, mut n) in art.into_iter().enumerate() {
        n.id = NodeId(500 + i as u64);
        d.insert(Some(layer), i, n).unwrap();
    }
    d.raise_next_id(1000);
    let dir = Folder::new("placed-envelope-expand");
    let src = dir.file("strips.vectorcraft");
    write(&src, &vectorcraft_format::save_file(&d));

    // The document has something else under each name but "Plate".
    let mut s = session();
    parent_star(&mut s);
    let host = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    host.swatches.push(spot("Ink", GREEN));
    host.patterns.push(tile(801, RED));
    give(host, 1);
    // A field and an entry that this version does not read stay in the stored brush library.
    let entries = |d: &Document| d.unknown[vectorcraft_brush::DOC_KEY].as_array().unwrap().clone();
    let stored = host.unknown.get_mut(vectorcraft_brush::DOC_KEY).unwrap().as_array_mut().unwrap();
    stored[0]["extra"] = json!(7);
    stored.push(json!({"name": "Later", "type": "later"}));
    let before = entries(host);
    let id = place(&mut s, &src);
    let host = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    host.raise_next_id(1000);
    let mut path = Node::path(NodeId(502), shapes::rectangle(Rect::new(110.0, 110.0, 120.0, 120.0)), look(GREEN));
    path.name = Some("Host".into());
    host.insert(Some(host.layers[0].id), usize::MAX, path).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, 502]})).unwrap();
    let envelope = NodeId(s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap()["id"].as_u64().unwrap());
    // The brush, the pattern and the mask stay as they are on the bent art.
    s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
    // The envelope's opacity mask, white over all of it, has the id of an object of the file.
    let host = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    host.raise_next_id(1000);
    let white = Node::path(NodeId(501), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), look([255; 3]));
    host.node_mut(envelope).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(white, true)));
    s.execute("object.envelope.expand", &json!({})).unwrap();

    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.node(NodeId(502)).unwrap().name.as_deref(), Some("Host"));
    let mut used = std::collections::BTreeSet::new();
    let mut ids = std::collections::BTreeSet::new();
    vectorcraft_doc::swatches::walk_with_masks(doc.node(envelope).unwrap(), &mut |n| {
        assert!(ids.insert(n.id), "two objects have the id {:?}", n.id);
        match &n.kind {
            NodeKind::Image(im) => {
                assert!(doc.images.contains_key(&im.key), "{}", im.key);
                used.insert("image".to_owned());
            }
            NodeKind::SymbolInstance { symbol, .. } => {
                used.insert(format!("symbol {symbol}"));
            }
            _ => {}
        }
        for item in &n.appearance.items {
            match item.paint() {
                Paint::Pattern { pattern, .. } => used.insert(format!("pattern {pattern}")),
                Paint::Solid { swatch: Some(name), .. } => used.insert(format!("swatch {name}")),
                _ => false,
            };
            if let AppearanceItem::Stroke(stroke) = item
                && let Some(brush) = &stroke.brush
            {
                used.insert(format!("brush {brush}"));
            }
        }
    });
    let want = ["brush Nib 2", "image", "pattern Tile 2", "swatch Plate", "symbol Star 2"];
    assert_eq!(used.iter().map(String::as_str).collect::<Vec<_>>(), want, "Ink keeps its color without a link");
    assert_eq!(doc.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Star", "Star 2"]);
    assert!(doc.pattern("Tile 2").is_some());
    assert_eq!((doc.swatch("Ink"), doc.swatch("Plate")), (Some(&spot("Ink", GREEN)), Some(&spot("Plate", RED))));
    let brushes = vectorcraft_brush::library(doc);
    let kind = |name: &str| brushes.iter().find(|b| b.name == name).map(|b| &b.kind);
    assert_eq!((kind("Nib"), kind("Nib 2")), (Some(&nib(1).kind), Some(&nib(0).kind)));
    let after = entries(doc);
    assert_eq!(after[..before.len()], before[..], "the stored brushes stay as they were");
    assert_eq!(after[before.len()..].iter().map(|b| &b["name"]).collect::<Vec<_>>(), ["Nib 2"]);
    // The art has no id of an object outside it.
    doc.symbols.iter().flat_map(|s| [s.art.id]).chain(doc.layers.iter().map(|l| l.id)).for_each(|id| assert!(!ids.contains(&id), "{id:?}"));
    assert!(ids.iter().all(|id| id.0 < doc.peek_next_id()));
    // The placement covers (150, 125) to (250, 175).
    let shown = picture(&s);
    for (x, want) in [(162, RED), (187, BLUE), (212, GREEN), (237, BLUE)] {
        let got = picture_at(&shown, x, 150);
        assert!(near(got, want), "at {x}: {got:?}");
    }

    s.execute("edit.undo", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(matches!(doc.node(envelope).unwrap().kind, NodeKind::Envelope { .. }));
    assert_eq!((doc.symbols.len(), doc.swatch("Plate")), (1, None), "one undo step");
}

/// Expand Envelope and Expand leave the art of a placed file in an envelope where Transform effects
/// with Random on put it on the canvas, on an object of the file, in the art of a symbol and in a
/// pattern tile: the shares come from the ids in the file, also when an object beside the placed one
/// has the same id.
#[test]
fn expanding_a_placed_document_keeps_the_results_of_random_effects() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-random-effects");
    let left = |s: &Session| {
        let shown = picture(s);
        (0..400).find(|x| near(picture_at(&shown, *x, 150), RED)).unwrap()
    };
    for holder in ["path", "symbol", "pattern"] {
        let mut art = rect(502, 0.0, 10.0, look(RED));
        let params = json!({"moveH": 80, "random": true});
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        let mut d = Document::new(100.0, 50.0);
        if holder == "symbol" {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Bar".into(), art: Arc::new(art) });
            art = Node::new(NodeId(503), NodeKind::SymbolInstance { symbol: "Bar".into(), xf: craft_geom::Affine::IDENTITY });
        } else if holder == "pattern" {
            let tile = Rect::new(0.0, 0.0, 100.0, 50.0);
            d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Bar", vec![Arc::new(art)]) });
            art = rect(503, 0.0, 100.0, Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Bar"), Paint::None, 0.0));
        }
        d.insert(Some(d.layers[0].id), 0, art).unwrap();
        d.raise_next_id(1000);
        let src = dir.file(&format!("{holder}.vectorcraft"));
        write(&src, &vectorcraft_format::save_file(&d));
        for (command, distort) in ["object.envelope.expand", "object.expand"].into_iter().flat_map(|command| [(command, false), (command, true)]) {
            let mut s = session();
            let id = place(&mut s, &src);
            let host = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            host.raise_next_id(1000);
            let beside = Node::path(NodeId(502), shapes::rectangle(Rect::new(110.0, 110.0, 120.0, 120.0)), look(BLUE));
            host.insert(Some(host.layers[0].id), usize::MAX, beside).unwrap();
            s.execute("select.set", &json!({"ids": [id.0, 502]})).unwrap();
            s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
            s.execute("object.envelope.options", &json!({"distortAppearance": distort})).unwrap();
            let before = left(&s);
            s.execute(command, &json!({})).unwrap();
            assert!(!s.doc().unwrap().doc.has_placed());
            let after = left(&s);
            assert!(before.abs_diff(after) <= 1, "{command}, {holder}, distort {distort}: from {before} to {after}");
        }
    }
}

/// The art of a placed file is smaller than its page, which the envelope around it maps from. Selected in the
/// envelope and replaced by its art, it keeps its place and size, and the envelope stays.
#[test]
fn replacing_a_placed_document_in_an_envelope_keeps_its_look() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-in-envelope");
    let mut d = Document::new(100.0, 50.0);
    d.insert(Some(d.layers[0].id), 0, rect(502, 40.0, 60.0, look(RED))).unwrap();
    d.raise_next_id(1000);
    let src = dir.file("bar.vectorcraft");
    write(&src, &vectorcraft_format::save_file(&d));
    for command in ["object.expand", "links.embed"] {
        let mut s = session();
        let id = place(&mut s, &src);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        // The placement covers x from 150 to 250.
        let red = |s: &Session| {
            let shown = picture(s);
            (0..400).filter(|x| near(picture_at(&shown, *x, 150), RED)).collect::<Vec<_>>()
        };
        let before = red(&s);
        assert_eq!((before.first(), before.last()), (Some(&190), Some(&209)), "{command}");
        s.execute(command, &json!({"ids": [id.0]})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let mut envelopes = 0;
        doc.walk(|n| envelopes += usize::from(matches!(n.kind, NodeKind::Envelope { .. })));
        assert_eq!((doc.has_placed(), envelopes), (false, 1), "{command}");
        assert_eq!(red(&s), before, "{command}");
    }
}

/// Embed on a placed document in an envelope that is in the art of a symbol, a graph design, a pattern or an opacity
/// mask leaves the box that the envelope maps from: the frame of a file placed at the bounds of its art, which
/// has the stroke of that art in it.
#[test]
fn embedding_a_placed_document_in_a_stored_envelope_keeps_the_box_of_the_envelope() {
    use std::sync::Arc;
    use vectorcraft_doc::live::envelope_source;
    let dir = Folder::new("placed-in-stored-envelope");
    let mut d = Document::new(100.0, 50.0);
    let paint = |c: [u8; 3]| Paint::solid(Color::rgb8(c[0], c[1], c[2]));
    d.insert(Some(d.layers[0].id), 0, rect(502, 40.0, 60.0, Appearance::basic(paint(RED), paint(BLUE), 10.0))).unwrap();
    d.raise_next_id(1000);
    let src = dir.file("bar.vectorcraft");
    write(&src, &vectorcraft_format::save_file(&d));
    for stored in ["symbol", "graph design", "pattern", "opacity mask"] {
        let mut s = session();
        let r = s.execute("file.place", &json!({"path": src, "crop": "bounding", "at": [200, 150]})).unwrap();
        let id = NodeId(r["ids"][0].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let envelope = d.parent_of(id).unwrap();
        let art = d.node(envelope).unwrap().clone();
        let before = envelope_source(&art).unwrap().bounds;
        d.remove(envelope).unwrap();
        match stored {
            "symbol" => d.symbols.push(vectorcraft_doc::Symbol { name: "Stored".into(), art: Arc::new(art), dynamic: false }),
            "graph design" => d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Stored".into(), art: Arc::new(art) }),
            "pattern" => d.patterns.push(vectorcraft_doc::PatternDef::new("Stored", vec![Arc::new(art)])),
            _ => {
                let mut owner = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(BLUE));
                owner.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
                d.insert(Some(d.layers[0].id), 0, owner).unwrap();
            }
        }
        let r = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
        assert_eq!(r["embedded"], json!([id.0]), "{stored}: {r}");
        let doc = &s.doc().unwrap().doc;
        let art = doc.stored_node(id).unwrap().0.geometric_bounds().unwrap();
        assert!(art.width() < before.width() - 5.0, "{stored}: the art without its stroke is narrower than the frame: {art:?}");
        let after = envelope_source(doc.stored_node(envelope).unwrap().0).unwrap().bounds;
        for (got, had) in [(after.x0, before.x0), (after.y0, before.y0), (after.x1, before.x1), (after.y1, before.y1)] {
            assert!((got - had).abs() < 1e-6, "{stored}: {before:?} became {after:?}");
        }
    }
}

/// New values for a Transform effect whose random results an expansion kept make it a plain one, also
/// when the values it had, `randomSettled` included, are given with them. Hiding it, or giving it the
/// values it has, does not, also when a file stores a number as text and a switch as a number.
#[test]
fn an_edited_transform_effect_no_longer_keeps_random_results() {
    for (move_h, random) in [(json!(25), json!(false)), (json!("25 pt"), json!(0))] {
        edits_of_a_settled_transform(&move_h, &random);
    }
}

/// [`an_edited_transform_effect_no_longer_keeps_random_results`] for one way to store the effect's values.
fn edits_of_a_settled_transform(move_h: &Value, random: &Value) {
    let mut s = session();
    let mut art = rect(502, 0.0, 10.0, look(RED));
    let map = json!([0.0, 1.0, -1.0, 0.0]);
    let params = json!({"moveH": move_h, "random": random, "randomSettled": true, "referenceMap": map, "moveMap": map});
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let host = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    host.raise_next_id(1000);
    host.insert(Some(host.layers[0].id), usize::MAX, art).unwrap();
    for (edit, kept) in [
        (json!({"visible": false}), true),
        (json!({"params": {"moveH": 25.0, "scaleH": 100, "random": false, "randomSettled": true}}), true),
        (json!({"params": {"moveH": 25, "referenceMap": [0, 1, -1, 0], "moveMap": [0, 1, -1, 0], "randomSettled": true}}), true),
        (json!({"params": {"moveH": 25, "rotate": 90, "randomSettled": true}}), false),
    ] {
        let mut p = json!({"ids": [502], "index": 0, "item": null});
        p.as_object_mut().unwrap().extend(edit.as_object().unwrap().clone());
        s.execute("effect.setParams", &p).unwrap();
        let effect = &s.doc().unwrap().doc.node(NodeId(502)).unwrap().appearance.effects[0];
        let moved = vectorcraft_doc::random_transform::number(&effect.params, "moveH");
        assert_eq!((moved, effect.params.get("randomSettled").is_some()), (Some(25.0), kept), "{edit} over {move_h}");
    }
}

/// An effect of another kind keeps a stored `randomSettled` parameter when other values change: only
/// a Transform effect gives it a meaning.
#[test]
fn an_edited_effect_of_another_kind_keeps_a_stored_random_settled() {
    let mut s = session();
    let mut art = rect(502, 0.0, 10.0, look(RED));
    let params = json!({"size": 5, "randomSettled": true});
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.roughen".into(), params, visible: true });
    let host = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    host.raise_next_id(1000);
    host.insert(Some(host.layers[0].id), usize::MAX, art).unwrap();
    s.execute("effect.setParams", &json!({"ids": [502], "index": 0, "item": null, "params": {"size": 8}})).unwrap();
    let effect = &s.doc().unwrap().doc.node(NodeId(502)).unwrap().appearance.effects[0];
    assert_eq!((effect.params["size"].as_f64(), effect.params.get("randomSettled")), (Some(8.0), Some(&json!(true))));
}

/// A rectangle from `x0` to `x1`, 50 pt high.
fn rect(id: u64, x0: f64, x1: f64, look: Appearance) -> Node {
    Node::path(NodeId(id), shapes::rectangle(Rect::new(x0, 0.0, x1, 50.0)), look)
}

/// Expand Envelope and Expand on an envelope around a placed document that places another one bring
/// in the image of the inner file. A symbol whose art the envelope bends does not join the document.
#[test]
fn expanding_an_envelope_brings_in_the_image_of_a_document_placed_in_the_placed_one() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for command in ["object.envelope.expand", "object.expand"] {
        let dir = Folder::new("placed-envelope-nested");
        let (photo, card) = (dir.file("photo.vectorcraft"), dir.file("card.vectorcraft"));
        let mut d = Document::new(100.0, 50.0);
        let bytes = crate::tests_links::png(100, 50, BLUE);
        d.images.insert("photo".into(), vectorcraft_doc::ImageBlob::new("image/png", bytes));
        let image = vectorcraft_doc::ImageObject {
            key: "photo".into(),
            width: 100,
            height: 50,
            xf: craft_geom::Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let art = Node::new(NodeId(900), NodeKind::Image(Box::new(image)));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Photo".into(), art: Arc::new(art) });
        let (layer, id) = (d.layers[0].id, d.alloc_id());
        d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Photo".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
        write(&photo, &vectorcraft_format::save_file(&d));
        let mut s = session();
        place(&mut s, &photo);
        save(&mut s, &card);
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let id = place(&mut s, &card);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
        s.execute(command, &json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(!doc.has_placed(), "{command}");
        let mut images = 0;
        doc.walk(|n| match &n.kind {
            NodeKind::Image(im) => {
                images += 1;
                assert!(doc.images.contains_key(&im.key), "{command}: {}", im.key);
            }
            NodeKind::SymbolInstance { .. } => panic!("{command}: a symbol instance stays"),
            _ => {}
        });
        assert!(images > 0, "{command}");
        assert!(near(centre_colour(doc), BLUE), "{command}: {:?}", centre_colour(doc));
        assert!(!doc.symbols.iter().any(|s| s.name.contains("Photo")), "{command}: its art is drawn, not the symbol");
    }
}

/// Convert to Symbol Set on a Repeater of an envelope around a Repeat and a placed document brings
/// in the symbol that the document's art shows. The new symbol takes another name than that one.
#[test]
fn a_symbol_set_of_an_envelope_brings_in_the_resources_of_a_placed_document() {
    use vectorcraft_doc::{OpacityMask, Symbol};

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-envelope-symbol-set");
    let src = dir.file("masked.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    d.symbols.push(Symbol { dynamic: false, name: "Star".into(), art: Arc::new(rect(900, 0.0, 100.0, look([255; 3]))) });
    let star = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Star".into(), xf: craft_geom::Affine::IDENTITY });
    let mut mask = OpacityMask::new(star, true);
    mask.linked = false;
    let mut masked = rect(902, 0.0, 100.0, look(BLUE));
    masked.extras_mut().mask = Some(Box::new(mask));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, masked).unwrap();
    d.raise_next_id(1000);
    write(&src, &vectorcraft_format::save_file(&d));

    let mut s = session();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let placed = place(&mut s, &src);
    let tile = id(s.execute("shape.rectangle", &json!({"x": 160, "y": 135, "width": 5, "height": 5})).unwrap());
    let grid = json!({"ids": [tile], "rows": 1, "cols": 3, "hSpacing": 2, "vSpacing": 2});
    let repeat = id(s.execute("object.repeat.grid", &grid).unwrap());
    s.execute("select.set", &json!({"ids": [placed.0, repeat]})).unwrap();
    let envelope = id(s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap());
    // The mask stays as it is on the bent art.
    s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(envelope)).unwrap().name = Some("Star".into());
    let around = id(s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap());
    let options = json!({"ids": [envelope, around], "boundary": around, "clipped": false});
    s.execute("object.repeater.make", &options).unwrap();
    s.execute("object.repeater.toSymbolSet", &json!({})).unwrap();

    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Star", "Star 2"]);
    let (mut files, mut masks) = (0, vec![]);
    vectorcraft_doc::swatches::walk_with_masks(&doc.symbols[1].art, &mut |n| match &n.kind {
        NodeKind::PlacedDocument(_) => files += 1,
        NodeKind::SymbolInstance { symbol, .. } => masks.push(symbol.clone()),
        _ => {}
    });
    assert_eq!(files, 0, "the new symbol holds the art of the file");
    assert_eq!(masks, ["Star"], "the mask shows the symbol of the file");
}

/// Placing a file without Link, Break Link and Expand Envelope bring in the design that a graph of
/// the file draws its columns with, under a free name where the document has another of that name,
/// as one undo step. New data draws the columns with it again. A save for a version before placed
/// documents holds the design in the same way.
#[test]
fn placed_graphs_keep_the_designs_of_their_file() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let coin = |s: &mut Session, c: [u8; 3]| {
        let art = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look(c));
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Coin".into(), art: Arc::new(art) });
        d.raise_next_id(1000);
    };
    let dir = Folder::new("placed-graph-designs");
    let src = dir.file("sales.vectorcraft");
    let mut s = session();
    coin(&mut s, RED);
    let graph = json!({"type": "column", "x": 100, "y": 75, "width": 200, "height": 150, "csv": ",2024\nQ1,3\nQ2,5"});
    let id = s.execute("graph.create", &graph).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("graph.column", &json!({"design": "Coin"})).unwrap();
    save(&mut s, &src);

    for way in ["place", "break link", "envelope", "older version"] {
        let mut s = session();
        coin(&mut s, BLUE);
        if way == "place" {
            s.execute("file.place", &json!({"path": src, "link": false, "at": [200, 150]})).unwrap();
        } else if way == "older version" {
            place(&mut s, &src);
            let older = dir.file("older.vectorcraft");
            s.execute("file.saveCopy", &json!({"path": older, "version": vectorcraft_format::PLACED_SINCE - 1})).unwrap();
            s = session();
            open(&mut s, &older);
            assert!(!s.doc().unwrap().doc.has_placed());
        } else {
            let id = place(&mut s, &src);
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            if way == "break link" {
                s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
            } else {
                s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
                s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
                s.execute("object.envelope.expand", &json!({})).unwrap();
            }
        }
        // The design of each name, by its fill.
        let designs = |s: &Session| -> Vec<(String, Paint)> {
            s.doc().unwrap().doc.graph_designs.iter().map(|g| (g.name.clone(), g.art.appearance.fill_paint())).collect()
        };
        let solid = |[r, g, b]: [u8; 3]| Paint::solid(Color::rgb8(r, g, b));
        assert_eq!(designs(&s), [("Coin".to_owned(), solid(BLUE)), ("Coin 2".to_owned(), solid(RED))], "{way}");
        let mut graphs = vec![];
        s.doc().unwrap().doc.walk(|n| graphs.extend(n.extras().graph.as_deref().map(|g| (n.id, g.series_columns.clone()))));
        let [(graph, columns)] = graphs.as_slice() else { panic!("{way}: one graph") };
        assert_eq!(columns.iter().flatten().map(|c| c.design.as_str()).collect::<Vec<_>>(), ["Coin 2"], "{way}");

        s.execute("select.set", &json!({"ids": [graph.0]})).unwrap();
        s.execute("graph.setData", &json!({"id": graph.0, "csv": ",2024\nQ1,4\nQ2,1"})).unwrap();
        let mut fills = vec![];
        s.doc().unwrap().doc.node(*graph).unwrap().walk(&mut |n| fills.push(n.appearance.fill_paint()));
        assert!(fills.contains(&solid(RED)) && !fills.contains(&solid(BLUE)), "{way}: {fills:?}");

        if way == "older version" {
            continue;
        }
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(designs(&s), [("Coin".to_owned(), solid(BLUE))], "{way}: one undo step");
    }
}

/// Two files in `dir` with the same graph, whose columns name the design `Coin`: one that lacks the
/// design and one that holds it.
fn coin_graphs(dir: &Folder) -> [String; 2] {
    let [lacking, complete] = ["lacking.vectorcraft", "complete.vectorcraft"].map(|name| dir.file(name));
    let mut s = session();
    let art = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look(RED));
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Coin".into(), art: Arc::new(art) });
    d.raise_next_id(1000);
    let graph = json!({"type": "column", "x": 100, "y": 75, "width": 200, "height": 150, "csv": ",2024\nQ1,3\nQ2,5"});
    let id = s.execute("graph.create", &graph).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("graph.column", &json!({"design": "Coin"})).unwrap();
    save(&mut s, &complete);
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).graph_designs.clear();
    save(&mut s, &lacking);
    [lacking, complete]
}

/// A placed graph can name a design that its file does not hold. Replacing the placed art with a
/// file that holds the design brings it in under its own name, which no other graph gives.
#[test]
fn replacing_a_placed_graph_frees_the_name_of_the_design_it_lacks() {
    let dir = Folder::new("placed-graph-replace");
    let [lacking, complete] = coin_graphs(&dir);
    let mut s = session();
    let id = s.execute("file.place", &json!({"path": lacking, "link": false})).unwrap()["ids"][0].clone();
    let mut named = vec![];
    s.doc().unwrap().doc.walk(|n| named.extend(n.extras().graph.iter().flat_map(|g| g.design_names().map(str::to_owned))));
    assert_eq!(named, ["Coin"], "the placed graph names the design");
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("file.place", &json!({"path": complete, "link": false, "replace": true})).unwrap();
    let designs: Vec<_> = s.doc().unwrap().doc.graph_designs.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(designs, ["Coin"]);
}

/// The art of a pattern and of a graph design keeps the values that random Transform effects take in the
/// file when the file is placed without a link.
#[test]
fn random_transforms_in_patterns_and_graph_designs_keep_their_values_as_objects() {
    use vectorcraft_doc::random_transform::{flag, num, share};

    let dir = Folder::new("placed-random-definitions");
    let [_, complete] = coin_graphs(&dir);
    let mut d = vectorcraft_format::load(&std::fs::read(&complete).unwrap()).unwrap();
    d.title = "placed-random-definitions".into();
    let random = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 40, "random": true}), visible: true };
    let mut tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), look(BLUE));
    tile.appearance.effects.push(random.clone());
    let design = Arc::make_mut(&mut d.graph_designs[0].art);
    design.appearance.effects.push(random);
    let in_file = [design.id, tile.id].map(|id| 40.0 * share(id.0, 2));
    d.patterns.push(vectorcraft_doc::PatternDef::new("Random tile", vec![Arc::new(tile)]));
    let paint = Appearance::basic(Paint::Pattern { pattern: "Random tile".into(), xf: Default::default() }, Paint::None, 0.0);
    let tiled = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 40.0)), paint);
    d.insert(Some(d.layers[0].id), 0, tiled).unwrap();
    let path = dir.file("random.vectorcraft");
    write(&path, &vectorcraft_format::save_file(&d));

    let mut s = session();
    s.execute("file.place", &json!({"path": path, "link": false})).unwrap();
    let mut moves = vec![];
    s.doc().unwrap().doc.visit_stored(|n, _| {
        for e in n.appearance.effects.iter().filter(|e| e.id == "distort.transform") {
            assert!(!flag(&e.params, "random", false), "{} is still random", e.params);
            moves.push(num(&e.params, "moveH", 0.0));
        }
    });
    for want in in_file {
        assert!(moves.iter().any(|got| (got - want).abs() < 1e-6), "{want} is not in {moves:?}");
    }
}

/// A graph in the art of a brush names a design that the document lacks. A save for an older
/// version gives the placed file's design another name, so that graph does not draw with it.
#[test]
fn a_design_saved_for_older_versions_leaves_the_name_a_brush_graph_gives() {
    let dir = Folder::new("placed-graph-brush");
    let [lacking, complete] = coin_graphs(&dir);
    let chart = vectorcraft_format::load(&std::fs::read(&lacking).unwrap()).unwrap().layers[0].children().unwrap()[0].clone();
    let mut s = session();
    let kind = vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art: Node::clone(&chart), ..Default::default() });
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    vectorcraft_brush::store(d, &[vectorcraft_brush::Brush { name: "Chart".into(), kind }]);
    d.raise_next_id(5000);
    place(&mut s, &complete);
    let older = dir.file("older.vectorcraft");
    s.execute("file.saveCopy", &json!({"path": older, "version": vectorcraft_format::PLACED_SINCE - 1})).unwrap();
    let mut s = session();
    open(&mut s, &older);
    let d = &s.doc().unwrap().doc;
    let designs: Vec<_> = d.graph_designs.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(designs, ["Coin 2"]);
    let mut named = vec![];
    d.walk(|n| named.extend(n.extras().graph.iter().flat_map(|g| g.design_names().map(str::to_owned))));
    assert_eq!(named, ["Coin 2"], "the placed graph");
}

/// Convert to Symbol Set expands an envelope that holds a Repeat, so the image of a document placed
/// in that envelope joins the document that the new symbol is in. A symbol in an opacity mask of the
/// file joins it too, and the new symbol gets another name.
#[test]
fn converting_a_repeater_brings_in_the_resources_of_a_document_placed_in_its_envelope() {
    let dir = Folder::new("placed-envelope-symbol-set");
    let photo = dir.file("photo.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    d.images.insert("photo".into(), vectorcraft_doc::ImageBlob::new("image/png", crate::tests_links::png(100, 50, BLUE)));
    let image = vectorcraft_doc::ImageObject {
        key: "photo".into(),
        width: 100,
        height: 50,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let (layer, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(image)))).unwrap();
    let white = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look([255; 3]));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "New Symbol".into(), art: Arc::new(white) });
    let shown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "New Symbol".into(), xf: craft_geom::Affine::IDENTITY });
    let mut masked = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 20.0)), look(RED));
    let mut mask = vectorcraft_doc::OpacityMask::new(shown, true);
    mask.linked = false;
    masked.extras_mut().mask = Some(Box::new(mask));
    d.insert(Some(layer), 1, masked).unwrap();
    write(&photo, &vectorcraft_format::save_file(&d));

    let mut s = session();
    let mut rect = |x: f64, y: f64, width: f64, height: f64| {
        s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap()["id"].clone()
    };
    let (boundary, dot) = (rect(0.0, 0.0, 400.0, 300.0), rect(160.0, 140.0, 10.0, 10.0));
    let repeat = s.execute("object.repeat.grid", &json!({"ids": [dot], "rows": 1, "cols": 2})).unwrap()["id"].clone();
    let id = place(&mut s, &photo);
    s.execute("select.set", &json!({"ids": [id.0, repeat]})).unwrap();
    let envelope = s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap()["id"].clone();
    // The mask stays as it is on the bent art.
    s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
    s.execute("object.repeater.make", &json!({"ids": [envelope, boundary], "boundary": boundary, "clipped": false})).unwrap();
    let converted = s.execute("object.repeater.toSymbolSet", &json!({})).unwrap();

    let doc = &s.doc().unwrap().doc;
    assert_eq!(converted["symbols"], json!(["New Symbol 2"]));
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["New Symbol", "New Symbol 2"]);
    let mut images = 0;
    doc.symbols[1].art.walk(&mut |n| match &n.kind {
        NodeKind::Image(im) => {
            images += 1;
            assert!(doc.images.contains_key(&im.key), "{}", im.key);
        }
        NodeKind::PlacedDocument(p) => panic!("{} stays placed", p.link.name()),
        _ => {}
    });
    assert!(images > 0, "the symbol shows the image of the file");
}

/// A document at `path`: a red rectangle over the 100×50 artboard with an unlinked opacity mask
/// that shows its left half, put in the document as `kind` says ([`write_with_effect`]).
fn unlinked_mask_source(path: &str, kind: &str) {
    let mut d = Document::new(100.0, 50.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(RED));
    let white = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look([255; 3]));
    let mut mask = vectorcraft_doc::OpacityMask::new(white, true);
    mask.linked = false;
    art.extras_mut().mask = Some(Box::new(mask));
    write_with_effect(path, d, art, kind);
}

/// Writes `d` to `path` with `art` in it: directly for the `kind`s "path" and "path effect", else
/// as an instance of a symbol holding it. "path effect" and "instance effect" inset the path or
/// instance 5 pt by an Offset Path effect, and "group effect" moves the instance 5 pt right by a
/// Transform effect on a group around it.
fn write_with_effect(path: &str, mut d: Document, mut art: Node, kind: &str) {
    if !kind.starts_with("path") {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
        art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: craft_geom::Affine::IDENTITY });
    }
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    if matches!(kind, "path effect" | "instance effect") {
        art.appearance.effects.push(effect("path.offsetPath", json!({"offset": -5})));
    }
    if kind == "group effect" {
        art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        art.appearance.effects.push(effect("distort.transform", json!({"moveH": 5})));
    }
    d.insert(Some(d.layers[0].id), 0, art).unwrap();
    write(path, &vectorcraft_format::save_file(&d));
}

/// Flattening draws the art of a moved and scaled placed document through its unlinked opacity
/// masks where the canvas does, those in the art of its symbols, with geometry effects on them or
/// not, and of a document placed in it included. Masked art becomes an image drawn as the canvas
/// draws it; [`flattened_effects_of_a_placed_document_take_its_scale`] covers the planned shapes.
#[test]
fn flattening_places_a_placed_documents_unlinked_opacity_masks_with_its_art() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-placed-unlinked-masks");
    let kinds = ["path", "symbol", "instance effect", "group effect"];
    for (kind, nested) in kinds.into_iter().flat_map(|kind| [(kind, false), (kind, true)]) {
        let mut src = dir.file(&format!("masked-{kind}.vectorcraft"));
        unlinked_mask_source(&src, kind);
        if nested {
            let mut outer = session();
            place(&mut outer, &src);
            src = dir.file(&format!("outer-{kind}.vectorcraft"));
            write(&src, &vectorcraft_format::save_file(&outer.doc().unwrap().doc));
        }
        for balance in [0, 100] {
            let mut s = session();
            let id = place(&mut s, &src);
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.execute("object.scale", &json!({"sx": 160})).unwrap();
            let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
            s.execute("transparency.set", &json!({"ids": [group], "opacity": 80})).unwrap();
            let before = picture(&s);
            // The placed art is 160 wide around x 200, so the mask shows it from x 120 to 200.
            let (shown, masked) = (picture_at(&before, 160, 150), picture_at(&before, 230, 150));
            assert!(shown[1] < 100 && near(masked, [255; 3]), "{kind}, nested {nested}: {shown:?}, {masked:?}");
            s.execute("object.flattenTransparency", &json!({"ids": [group], "balance": balance, "preserveAlpha": false, "antiAlias": false}))
                .unwrap();
            let after = picture(&s);
            assert!(!s.doc().unwrap().doc.has_placed());
            let share = changed(&before, &after);
            assert!(share < 0.005, "{kind}, nested {nested}, balance {balance}: {share} of the picture changed");
            // The image holds the canvas's picture, where a 5 pt inset or move at 160% starts the art at x 128.
            if kind.ends_with("effect") {
                let (outside, inside) = (picture_at(&after, 126, 150), picture_at(&after, 130, 150));
                assert!(near(outside, [255; 3]) && inside[1] < 100, "{kind}, nested {nested}, balance {balance}: {outside:?}, {inside:?}");
            }
        }
    }
}

/// The paths flattening gives art with geometry effects in a placed document at 160% take that
/// scale: a 5 pt inset or move is 8 pt, and a 4 pt stroke is 6.4 pt wide.
#[test]
fn flattened_effects_of_a_placed_document_take_its_scale() {
    fn path_bounds(n: &Node, out: &mut Vec<Rect>) {
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => out.extend(n.geometric_bounds()),
            NodeKind::Image(_) => panic!("flat colors stay vector"),
            _ => n.children().into_iter().flatten().for_each(|c| path_bounds(c, out)),
        }
    }

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-placed-effect-scale");
    // The edges of the 80 by 30 rectangle at (10, 10) after the effect, in the file.
    let inset = Rect::new(15.0, 15.0, 85.0, 35.0);
    let moved = Rect::new(15.0, 10.0, 95.0, 40.0);
    let kinds = [("path effect", inset), ("instance effect", inset), ("group effect", moved)];
    for ((kind, edge), nested) in kinds.into_iter().flat_map(|k| [(k, false), (k, true)]) {
        let mut d = Document::new(100.0, 50.0);
        let paint = |[r, g, b]: [u8; 3]| Paint::solid(Color::rgb8(r, g, b));
        let look = Appearance::basic(paint(RED), paint(BLUE), 4.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look);
        let mut src = dir.file(&format!("{kind}.vectorcraft"));
        write_with_effect(&src, d, art, kind);
        if nested {
            let mut outer = session();
            place(&mut outer, &src);
            src = dir.file(&format!("outer-{kind}.vectorcraft"));
            write(&src, &vectorcraft_format::save_file(&outer.doc().unwrap().doc));
        }
        let mut s = session();
        let id = place(&mut s, &src);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.scale", &json!({"sx": 160})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("transparency.set", &json!({"ids": [group], "opacity": 80})).unwrap();
        // The stroke's left edge on the canvas is at x 140.8.
        let before = picture(&s);
        let (outside, stroke) = (picture_at(&before, 139, 150), picture_at(&before, 143, 150));
        assert!(near(outside, [255; 3]) && stroke[0] < 150, "{kind}, nested {nested}: {outside:?}, {stroke:?}");
        s.execute("object.flattenTransparency", &json!({"ids": [group], "balance": 100, "preserveAlpha": false})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(!doc.has_placed());
        let mut paths = vec![];
        doc.layers.iter().for_each(|l| path_bounds(l, &mut paths));
        // The stroke surrounds the fill's region, the smallest one.
        let all = paths.iter().copied().reduce(|a, b| a.union(b)).unwrap();
        let fill = paths.iter().copied().min_by(|a, b| a.area().total_cmp(&b.area())).unwrap();
        // The 100 by 50 page is centered on (200, 150) at 160%, and the stroke reaches 2 pt to
        // each side of the edge.
        let placement = craft_geom::Affine::new([1.6, 0.0, 0.0, 1.6, 120.0, 110.0]);
        for (got, reach) in [(all, 2.0), (fill, -2.0)] {
            let want = placement.transform_rect_bbox(edge.inflate(reach, reach));
            let gaps = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
            assert!(gaps.iter().all(|g| g.abs() < 0.1), "{kind}, nested {nested}: {got:?}, expected {want:?}");
        }
    }
}

/// A geometry effect on a placed document, or on a group around it, reshapes the art of the file's
/// symbols as the placement draws it: at 160% a 4 pt stroke is 6.4 pt wide, on the canvas and in
/// flattened art.
#[test]
fn an_effect_on_a_placed_document_keeps_the_scale_of_its_symbols_strokes() {
    fn paths(n: &Node, out: &mut Vec<Rect>) {
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => out.extend(n.geometric_bounds()),
            NodeKind::Image(_) => panic!("flat colors stay vector"),
            _ => n.children().into_iter().flatten().for_each(|c| paths(c, out)),
        }
    }

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-placed-own-effect");
    for (kind, on_group) in [("path", false), ("symbol", false), ("symbol", true)] {
        let mut d = Document::new(100.0, 50.0);
        let paint = |[r, g, b]: [u8; 3]| Paint::solid(Color::rgb8(r, g, b));
        let look = Appearance::basic(paint(RED), paint(BLUE), 4.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look);
        let src = dir.file(&format!("{kind}-{on_group}.vectorcraft"));
        write_with_effect(&src, d, art, kind);
        let mut s = session();
        let id = place(&mut s, &src);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.scale", &json!({"sx": 160})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("transparency.set", &json!({"ids": [group], "opacity": 80})).unwrap();
        let target = if on_group { group } else { id.0 };
        s.execute("effect.apply", &json!({"ids": [target], "item": null, "effect": "distort.transform", "params": {"moveH": 10}})).unwrap();
        // The stroke covers x 142.8 to 149.2 of the canvas.
        let before = picture(&s);
        let (outside, stroke) = (picture_at(&before, 141, 150), picture_at(&before, 146, 150));
        assert!(near(outside, [255; 3]) && stroke[0] < 150, "{kind}, on the group {on_group}: {outside:?}, {stroke:?}");
        s.execute("object.flattenTransparency", &json!({"ids": [group], "balance": 100, "preserveAlpha": false})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(!doc.has_placed());
        let mut found = vec![];
        doc.layers.iter().for_each(|l| paths(l, &mut found));
        let got = found.into_iter().reduce(|a, b| a.union(b)).unwrap();
        // The page is placed at (120, 110) at 160%, then moved 10 pt.
        let want = craft_geom::Affine::new([1.6, 0.0, 0.0, 1.6, 130.0, 110.0]).transform_rect_bbox(Rect::new(8.0, 8.0, 92.0, 42.0));
        let gaps = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
        assert!(gaps.iter().all(|g| g.abs() < 0.1), "{kind}, on the group {on_group}: {got:?}, expected {want:?}");
    }
}

/// Live evaluation gives the art of a placed document at 160% on its own, in an envelope and in a
/// blend at that scale: a 4 pt stroke is 6.4 pt wide and a shadow 5 pt away is 8 pt away, on a path
/// of the file and in a symbol's art. A symbol without effects takes the scale on its instance.
#[test]
fn live_art_of_a_placed_document_takes_its_scale() {
    use vectorcraft_render::effects;

    /// The widths of the painted strokes and the horizontal shadow offsets in `n`, the art of its
    /// symbols included. The page's rectangle, which clips the file's art, paints no stroke.
    fn measure(doc: &Document, n: &Node, out: &mut (Vec<f64>, Vec<f64>)) {
        out.1.extend(n.appearance.effects.iter().filter(|e| e.id == "stylize.dropShadow").filter_map(|e| e.params["x"].as_f64()));
        match &n.kind {
            NodeKind::SymbolInstance { .. } => measure(doc, &effects::outline_object(Some(doc), n).unwrap(), out),
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                out.0.extend(n.appearance.stroke().filter(|s| !s.paint.is_none()).map(|s| s.width));
            }
            _ => n.children().into_iter().flatten().for_each(|c| measure(doc, c, out)),
        }
    }

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-scale");
    for kind in ["path", "symbol", "plain symbol"] {
        let mut d = Document::new(100.0, 50.0);
        let paint = |[r, g, b]: [u8; 3]| Paint::solid(Color::rgb8(r, g, b));
        let look = Appearance::basic(paint(RED), paint(BLUE), 4.0);
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look);
        if kind != "plain symbol" {
            let params = json!({"x": 5, "y": 5, "blur": 5});
            art.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
        }
        let src = dir.file(&format!("{kind}.vectorcraft"));
        write_with_effect(&src, d, art, kind);
        for (holder, copies) in [("alone", 1), ("envelope", 1), ("blend", 3)] {
            let mut s = session();
            let mut ids = vec![place(&mut s, &src).0];
            if holder == "blend" {
                let r = s.execute("file.place", &json!({"path": src, "at": [200, 230]})).unwrap();
                ids.push(r["ids"][0].as_u64().unwrap());
            }
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            s.execute("object.scale", &json!({"sx": 160})).unwrap();
            let id = match holder {
                "envelope" => {
                    let r = s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
                    // The strokes and effects stay on the bent art.
                    s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
                    r["id"].as_u64().unwrap()
                }
                "blend" => s.execute("object.blend.make", &json!({"ids": ids, "steps": 1})).unwrap()["id"].as_u64().unwrap(),
                _ => ids[0],
            };
            let doc = s.doc().unwrap().doc.with_placed_art();
            let shown = effects::expand_live_deep(Some(&doc), doc.node(NodeId(id)).unwrap());
            let mut found = (vec![], vec![]);
            measure(&doc, &shown, &mut found);
            let (widths, shadows) = found;
            assert!(widths.len() == copies && widths.iter().all(|w| (w - 6.4).abs() < 1e-6), "{kind}, {holder}: {widths:?}");
            let shadowed = if kind == "plain symbol" { 0 } else { copies };
            assert!(shadows.len() == shadowed && shadows.iter().all(|x| (x - 8.0).abs() < 1e-6), "{kind}, {holder}: {shadows:?}");
        }
    }
}

/// A shadow in a placed document follows a placement that turns its art or stretches one side of it.
#[test]
fn a_shadow_in_live_art_of_a_placed_document_follows_the_placement() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-shadow");
    let mut d = Document::new(100.0, 50.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look(RED));
    let params = json!({"x": 5, "y": 3, "blur": 4});
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
    let src = dir.file("shadow.vectorcraft");
    write_with_effect(&src, d, art, "path");
    let quarter_turn = craft_geom::Affine::new([0.0, 1.0, -1.0, 0.0, 200.0, 0.0]);
    // The blur takes the mean scale: 1 under a turn and 2 under a stretch by 4.
    for (xf, want) in [(quarter_turn, [-3.0, 5.0, 4.0]), (craft_geom::Affine::scale_non_uniform(4.0, 1.0), [20.0, 3.0, 8.0])] {
        let mut s = session();
        let id = place(&mut s, &src);
        let doc = s.doc().unwrap().doc.with_placed_art();
        let mut n = doc.node(id).unwrap().clone();
        let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
        p.xf = xf;
        let shown = vectorcraft_render::effects::expand_live_deep(Some(&doc), &n);
        let mut found = vec![];
        shown.walk(&mut |n| found.extend(n.appearance.effects.iter().map(|e| ["x", "y", "blur"].map(|k| e.params[k].as_f64().unwrap()))));
        assert_eq!(found.len(), 1, "{xf:?}");
        assert!(found[0].iter().zip(want).all(|(got, want)| (got - want).abs() < 1e-6), "{xf:?}: {found:?}, expected {want:?}");
    }
}

/// Transform moves in live placed art follow a turn, stretch or reflection on objects, paints and masks.
#[test]
fn transform_moves_in_live_art_of_a_placed_document_follow_the_placement() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-transform");
    let mut d = Document::new(100.0, 50.0);
    let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 5, "moveV": 3}), visible: true };
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), Appearance::default_art());
    art.appearance.effects.push(effect.clone());
    for item in &mut art.appearance.items {
        item.effects_mut().push(effect.clone());
    }
    let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(RED));
    mask.appearance.effects.push(effect);
    art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    let src = dir.file("transform.vectorcraft");
    write_with_effect(&src, d, art, "path");
    let quarter_turn = craft_geom::Affine::new([0.0, 1.0, -1.0, 0.0, 200.0, 0.0]);
    for (xf, want) in [
        (quarter_turn, [-3.0, 5.0]),
        (craft_geom::Affine::scale_non_uniform(4.0, 1.0), [20.0, 3.0]),
        (craft_geom::Affine::scale_non_uniform(-1.0, 1.0), [-5.0, 3.0]),
    ] {
        let mut s = session();
        let id = place(&mut s, &src);
        let doc = s.doc().unwrap().doc.with_placed_art();
        let mut n = doc.node(id).unwrap().clone();
        let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
        p.xf = xf;
        let shown = vectorcraft_render::effects::expand_live_deep(Some(&doc), &n);
        let mut found = vec![];
        vectorcraft_doc::swatches::walk_with_masks(&shown, &mut |n| {
            let effects = n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects()));
            for e in effects.filter(|e| e.id == "distort.transform") {
                found.push(["moveH", "moveV"].map(|k| e.params[k].as_f64().unwrap()));
            }
        });
        assert_eq!(found.len(), 4, "{xf:?}");
        assert!(found.iter().all(|got| got.iter().zip(want).all(|(got, want)| (got - want).abs() < 1e-6)), "{xf:?}: {found:?}");
    }
}

/// The live art of the document at `src` placed by `xf`.
fn live_art_placed_by(src: &str, xf: craft_geom::Affine) -> Node {
    let mut s = session();
    let id = place(&mut s, src);
    let doc = s.doc().unwrap().doc.with_placed_art();
    let mut n = doc.node(id).unwrap().clone();
    let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
    p.xf = xf;
    vectorcraft_render::effects::expand_live_deep(Some(&doc), &n)
}

/// The live art of a placed document cuts its symbols at their 9-slice guides in the file, then
/// places what that gives: the corner square keeps its size in the file and takes the scale of the
/// placement. An instance at its natural size scales as a whole, also where it stays an instance.
#[test]
fn live_art_of_a_placed_document_keeps_its_9_slice_guides() {
    use craft_geom::Affine;

    /// The boxes of the filled paths `n` draws, the art of its symbol instances included.
    fn boxes(doc: &Document, n: &Node, out: &mut Vec<Rect>) {
        match &n.kind {
            NodeKind::SymbolInstance { .. } => boxes(doc, &vectorcraft_render::effects::outline_object(Some(doc), n).unwrap(), out),
            NodeKind::Path { path, .. } if n.appearance.fill().is_some_and(|f| !matches!(f.paint, Paint::None)) => out.extend(path.bounds()),
            _ => n.children().into_iter().flatten().for_each(|c| boxes(doc, c, out)),
        }
    }

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-nine-slice");
    let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
    let (corner, center) = (Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(45.0, 45.0, 55.0, 55.0));
    let resized = Affine::scale_non_uniform(2.0, 1.5);
    // The guides are a quarter in from each edge: the 50 pt between them become 150 by 100 pt.
    let sliced = [Rect::new(0.0, 0.0, 200.0, 150.0), corner, Rect::new(85.0, 65.0, 115.0, 85.0)];
    let natural = [frame, corner, center];
    for (kind, in_file, xf) in [("instance", sliced, resized), ("nested", sliced, resized), ("own stroke", natural, Affine::IDENTITY)] {
        let mut d = Document::new(300.0, 200.0);
        let squares = natural.map(|r| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), look(RED))));
        let art = Node::group(d.alloc_id(), squares.to_vec());
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("Panel", Some(Default::default()));
        let mut art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf });
        if kind == "own stroke" {
            art.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
        }
        let src = dir.file(&format!("{kind}.vectorcraft"));
        write_with_effect(&src, d, art, if kind == "nested" { "symbol" } else { "path" });
        for placement in [
            Affine::IDENTITY,
            Affine::new([0.0, 1.0, -1.0, 0.0, 200.0, 0.0]),
            Affine::new([1.6, 0.0, 0.0, 1.6, 20.0, 10.0]),
            Affine::scale_non_uniform(2.0, 1.0),
        ] {
            let mut s = session();
            let id = place(&mut s, &src);
            let doc = s.doc().unwrap().doc.with_placed_art();
            let mut n = doc.node(id).unwrap().clone();
            let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
            p.xf = placement;
            let mut found = vec![];
            boxes(&doc, &vectorcraft_render::effects::expand_live_deep(Some(&doc), &n), &mut found);
            let want = in_file.map(|r| placement.transform_rect_bbox(r));
            let same = |(a, b): (&Rect, &Rect)| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|gap| gap.abs() < 1e-6);
            assert!(found.len() == want.len() && found.iter().zip(&want).all(same), "{kind}, {placement:?}: {found:?}, expected {want:?}");
        }
    }
}

/// A Transform effect that turns and stretches a placed document's art about its top left corner
/// turns the other way in reflected art, stretches the other axis in art turned by 90 degrees, and
/// keeps to the corner that was the top left one.
#[test]
fn transform_turns_in_live_art_of_a_placed_document_follow_the_placement() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-turning");
    let keys = ["rotate", "scaleH", "scaleV", "reference"];
    let mut d = Document::new(100.0, 50.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look(RED));
    let params = json!({"rotate": 30, "scaleH": 150, "scaleV": 100, "reference": 0});
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let src = dir.file("turning.vectorcraft");
    write_with_effect(&src, d, art, "path");
    for (xf, want) in [
        (craft_geom::Affine::scale_non_uniform(-1.0, 1.0), [-30.0, 150.0, 100.0, 2.0]),
        (craft_geom::Affine::new([0.0, 1.0, -1.0, 0.0, 200.0, 0.0]), [30.0, 100.0, 150.0, 2.0]),
        (craft_geom::Affine::scale(1.6), [30.0, 150.0, 100.0, 0.0]),
    ] {
        let mut found = vec![];
        live_art_placed_by(&src, xf).walk(&mut |n| found.extend(n.appearance.effects.iter().map(|e| keys.map(|k| e.params[k].as_f64().unwrap()))));
        assert_eq!(found, [want], "{xf:?}");
    }
}

/// A Transform effect that turns the art of a placed document by 180 degrees about its top left
/// corner turns it about that corner of the art in a document placed at an angle, reflected or
/// skewed: the art ends beside the corner, where the file has it.
#[test]
fn a_transform_in_live_art_of_a_turned_placed_document_keeps_its_reference_point() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-pivot");
    let mut d = Document::new(100.0, 50.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look(RED));
    let params = json!({"rotate": 180, "reference": 0});
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let src = dir.file("pivot.vectorcraft");
    write_with_effect(&src, d, art, "path");
    let turn = craft_geom::Affine::rotate(std::f64::consts::FRAC_PI_4);
    for xf in [
        turn,
        turn * craft_geom::Affine::scale_non_uniform(-1.6, 1.6),
        craft_geom::Affine::new([1.0, 0.0, 0.5, 1.0, 20.0, 0.0]),
        turn * craft_geom::Affine::scale_non_uniform(2.0, 1.0),
    ] {
        let mut found = vec![];
        live_art_placed_by(&src, xf).walk(&mut |n| {
            if let Some(path) = n.path_data().filter(|_| !n.appearance.effects.is_empty()) {
                found.extend(vectorcraft_render::effects::apply_geometry(&n.appearance.effects, path, path.bounds().unwrap()).bounds());
            }
        });
        let want = xf.transform_rect_bbox(Rect::new(-70.0, -20.0, 10.0, 10.0));
        let near = |b: &Rect| [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].iter().all(|d| d.abs() < 1e-6);
        assert!(found.len() == 1 && found.iter().all(near), "{xf:?}: {found:?}, expected {want:?}");
    }
}

/// The move of a Transform effect in a group that another one turns ends where the placement takes
/// it: after a quarter turn, which follows a horizontal stretch by swapping it to the other axis,
/// and after an eighth of a turn, which cannot follow it.
#[test]
fn transform_moves_in_live_placed_art_follow_later_transforms() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-transform-turned");
    for (rotate, group_scale, want) in [(90, [25.0, 400.0], [20.0, 0.0]), (45, [100.0, 100.0], [12.5, 7.5])] {
        let effect = |params| vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
        let mut d = Document::new(100.0, 50.0);
        let mut child = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look(RED));
        child.appearance.effects.push(effect(json!({"moveH": 5, "moveV": 0})));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(child)]);
        group.appearance.effects.push(effect(json!({"rotate": rotate, "scaleH": 100, "scaleV": 100})));
        let src = dir.file(&format!("turned-{rotate}.vectorcraft"));
        write_with_effect(&src, d, group, "path");
        let shown = live_art_placed_by(&src, craft_geom::Affine::scale_non_uniform(4.0, 1.0));
        let (mut moves, mut scales) = (vec![], vec![]);
        shown.walk(&mut |n| {
            for e in n.appearance.effects.iter().filter(|e| e.id == "distort.transform") {
                let read = |keys: [&str; 2]| keys.map(|k| e.params[k].as_f64().unwrap());
                if matches!(n.kind, NodeKind::Path { .. }) {
                    moves.push(read(["moveH", "moveV"]));
                } else {
                    scales.push(read(["scaleH", "scaleV"]));
                }
            }
        });
        let close = |got: &[[f64; 2]], want: [f64; 2]| got.len() == 1 && got[0].iter().zip(want).all(|(got, want)| (got - want).abs() < 1e-6);
        assert!(close(&moves, want), "{rotate}: {moves:?}, expected {want:?}");
        assert!(close(&scales, group_scale), "{rotate}: {scales:?}, expected {group_scale:?}");
    }
}

/// In a file whose group turns by an eighth of a turn, which cannot follow a horizontal stretch, the
/// moves in a document placed in that group end where the placement takes them, as those of the
/// group's own objects do: in a document at the file's size, in one turned by 90 degrees, in a
/// symbol's art and in a document that shows another. So they do when the group is evaluated before
/// the document in it.
#[test]
fn transform_moves_in_nested_placed_documents_follow_the_transforms_around_them() {
    use std::sync::Arc;
    use vectorcraft_render::effects;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-nested-transform");
    let effect = |params| vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
    let mut d = Document::new(100.0, 50.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look(RED));
    art.appearance.effects.push(effect(json!({"moveH": 5, "moveV": 0})));
    let badge = dir.file("badge.vectorcraft");
    write_with_effect(&badge, d, art, "path");
    // A document that shows the one at `src`, placed by `xf`, as `wrap` gives it.
    let holding = |name: &str, src: &str, xf: craft_geom::Affine, wrap: &dyn Fn(&mut Document, Node) -> Node| {
        let mut s = session();
        let id = place(&mut s, src);
        let mut d = Document::clone(&s.doc().unwrap().doc);
        let mut n = d.node(id).unwrap().clone();
        let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
        p.xf = xf;
        let n = wrap(&mut d, n);
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(n)];
        let path = dir.file(&format!("{name}.vectorcraft"));
        write(&path, &vectorcraft_format::save_file(&d));
        path
    };
    let middle = holding("middle", &badge, craft_geom::Affine::translate((20.0, 10.0)), &|_, n| n);
    let quarter_turn = craft_geom::Affine::new([0.0, 1.0, -1.0, 0.0, 200.0, 40.0]);
    let here = craft_geom::Affine::translate((60.0, 40.0));
    for (kind, src, xf, want) in [
        ("plain", &badge, here, [12.5, 7.5]),
        ("turned", &badge, quarter_turn, [7.5, 12.5]),
        ("symbol", &badge, here, [12.5, 7.5]),
        ("nested", &middle, here, [12.5, 7.5]),
    ] {
        let card = holding(kind, src, xf, &|d, mut n| {
            if kind == "symbol" {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Badge".into(), art: Arc::new(n) });
                n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY });
            }
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(n)]);
            group.appearance.effects.push(effect(json!({"rotate": 45})));
            group
        });
        let stretch = craft_geom::Affine::scale_non_uniform(4.0, 1.0);
        let live = live_art_placed_by(&card, stretch);
        let mut moves = vec![];
        live.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                moves.extend(n.appearance.effects.iter().map(|e| ["moveH", "moveV"].map(|k| e.params[k].as_f64().unwrap())));
            }
        });
        let close = |got: &[[f64; 2]]| got.len() == 1 && got[0].iter().zip(want).all(|(got, want)| (got - want).abs() < 1e-6);
        assert!(close(&moves), "{kind}: {moves:?}, expected {want:?}");

        // The same art, one level at a time: the group is evaluated with the document in it.
        let mut s = session();
        let id = place(&mut s, &card);
        let doc = s.doc().unwrap().doc.with_placed_art();
        let mut n = doc.node(id).unwrap().clone();
        let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
        p.xf = stretch;
        let shown = effects::expanded_live_group(Some(&doc), &n);
        let drawn = |art: &Node| {
            let mut found: Vec<Rect> = vec![];
            art.walk(&mut |n| {
                if matches!(n.kind, NodeKind::Group { .. }) && !n.appearance.effects.is_empty() {
                    effects::evaluate_container(Some(&doc), n).unwrap().walk(&mut |n| {
                        if matches!(n.kind, NodeKind::Path { .. }) && !n.appearance.fill_paint().is_none() {
                            found.extend(n.geometric_bounds());
                        }
                    });
                }
            });
            found
        };
        let (whole, stepped) = (drawn(&live), drawn(&shown));
        let gap = |a: &Rect, b: &Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().fold(0.0, |most: f64, d| most.max(d.abs()));
        assert!(whole.len() == 1 && stepped.len() == 1, "{kind}: {whole:?}, {stepped:?}");
        assert!(gap(&whole[0], &stepped[0]) < 1e-6, "{kind}, one level at a time: {stepped:?}, expected {whole:?}");
    }
}

/// A stretched document that shows another one in a turned group becomes objects. The document in it still
/// follows the turn, as before, and also once the objects are saved and read back.
#[test]
fn a_nested_placed_document_follows_the_transforms_around_it_after_the_outer_one_becomes_objects() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-nested-saved");
    let effect = |params| vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
    let mut d = Document::new(100.0, 50.0);
    d.title = "placed-nested-saved-badge".into();
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look(RED));
    art.appearance.effects.push(effect(json!({"moveH": 5, "moveV": 0})));
    let badge = dir.file("badge.vectorcraft");
    write_with_effect(&badge, d, art, "path");

    let mut s = session();
    let id = place(&mut s, &badge);
    let mut d = Document::clone(&s.doc().unwrap().doc);
    d.title = "placed-nested-saved-card".into();
    let mut n = d.node(id).unwrap().clone();
    let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("a placed document") };
    p.xf = craft_geom::Affine::translate((60.0, 40.0));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(n)]);
    group.appearance.effects.push(effect(json!({"rotate": 45})));
    *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(group)];
    let card = dir.file("card.vectorcraft");
    write(&card, &vectorcraft_format::save_file(&d));

    let mut s = session();
    let id = place(&mut s, &card);
    s.edit("Stretch", |d, _| {
        let NodeKind::PlacedDocument(p) = &mut d.node_mut(id).unwrap().kind else { panic!("a placed document") };
        p.xf = craft_geom::Affine::scale_non_uniform(4.0, 1.0);
        Ok(())
    })
    .unwrap();
    s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    // The moves of the badge's art, and what the turn around the badge does.
    let shown = |doc: &Document| {
        let mut around = vec![];
        doc.walk(|n| around.extend(matches!(n.kind, NodeKind::PlacedDocument(_)).then(|| n.extras().placed_around.as_deref().copied())));
        let doc = doc.with_placed_art();
        let mut moves: Vec<[f64; 2]> = vec![];
        vectorcraft_render::effects::expand_live_deep(Some(&doc), doc.node(id).unwrap()).walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                moves.extend(n.appearance.effects.iter().map(|e| ["moveH", "moveV"].map(|k| e.params[k].as_f64().unwrap())));
            }
        });
        (around, moves)
    };
    let objects = s.doc().unwrap().doc.clone();
    let read = vectorcraft_format::load(&vectorcraft_format::save_file(&objects)).unwrap();
    for (case, doc) in [("made", &*objects), ("read back", &read)] {
        let (around, moves) = shown(doc);
        assert!(matches!(around.as_slice(), [Some(_)]), "{case}: {around:?}");
        let [[h, v]] = moves.as_slice() else { panic!("{case}: one move: {moves:?}") };
        // The turn that stays on the group takes this move to where the file has it, stretched.
        assert!((h - 12.5).abs() < 1e-6 && (v - 7.5).abs() < 1e-6, "{case}: {moves:?}");
    }

    // Without the turn around it, the badge is drawn as any placed document that is stretched.
    let mut turned = None;
    objects.walk(|n| {
        let holds_badge = n.children().into_iter().flatten().any(|c| matches!(c.kind, NodeKind::PlacedDocument(_)));
        if holds_badge && !n.appearance.effects.is_empty() {
            turned = Some(n.id);
        }
    });
    s.edit("Remove the turn", |d, _| {
        d.node_mut(turned.unwrap()).unwrap().appearance.effects.clear();
        Ok(())
    })
    .unwrap();
    let (around, moves) = shown(&s.doc().unwrap().doc);
    assert!(matches!(around.as_slice(), [None]), "{around:?}");
    let [[h, v]] = moves.as_slice() else { panic!("one move: {moves:?}") };
    assert!((h - 20.0).abs() < 1e-6 && v.abs() < 1e-6, "{moves:?}");
}

/// Live evaluation gives a symbol of a placed document as its art when the art has a pattern fill
/// or an unlinked opacity mask, or shows another symbol whose art has a shadow: at 160%, each
/// takes the scale.
#[test]
fn symbols_that_depend_on_the_placement_are_given_as_their_art_in_live_art() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-symbol-art");
    for kind in ["pattern", "mask", "nested"] {
        let mut d = Document::new(100.0, 50.0);
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look(RED));
        match kind {
            "pattern" => {
                let tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), look(BLUE));
                d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]));
                *art.appearance = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0);
            }
            "mask" => {
                let white = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 10.0, 70.0, 40.0)), look([255; 3]));
                let mut mask = vectorcraft_doc::OpacityMask::new(white, true);
                mask.linked = false;
                art.extras_mut().mask = Some(Box::new(mask));
            }
            _ => {
                let params = json!({"x": 5, "y": 5, "blur": 5});
                art.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(art) });
                art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: craft_geom::Affine::IDENTITY });
            }
        }
        let src = dir.file(&format!("{kind}.vectorcraft"));
        write_with_effect(&src, d, art, "symbol");
        let shown = live_art_placed_by(&src, craft_geom::Affine::scale(1.6));
        // The scale of the pattern tiles, the left edge and width of the mask, or the shadow's offset.
        let mut found = vec![];
        shown.walk(&mut |n| {
            assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }), "{kind}: an instance is left");
            if let Some(Paint::Pattern { xf, .. }) = n.appearance.fill().map(|f| &f.paint) {
                found.push(xf.as_coeffs()[0]);
            }
            if let Some(mask) = &n.extras().mask {
                let (mask, art) = (mask.art.geometric_bounds().unwrap(), n.geometric_bounds().unwrap());
                found.extend([mask.x0 - art.x0, mask.width()]);
            }
            found.extend(n.appearance.effects.iter().map(|e| e.params["x"].as_f64().unwrap()));
        });
        let want: &[f64] = match kind {
            "pattern" => &[1.6],
            "mask" => &[16.0, 80.0],
            _ => &[8.0],
        };
        assert!(found.len() == want.len() && found.iter().zip(want).all(|(got, want)| (got - want).abs() < 1e-6), "{kind}: {found:?}");
    }
}

/// Live art of a placed document that is stretched four times across has the corners the canvas draws:
/// those of a live rectangle in the file, or in a symbol of it, are four times as wide as they are high.
#[test]
fn live_corners_of_a_placed_document_stretch_with_it() {
    use craft_geom::Affine;
    use vectorcraft_doc::LiveShape;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-corners");
    for kind in ["path", "symbol"] {
        let mut d = Document::new(100.0, 50.0);
        let xf = Affine::translate((50.0, 25.0));
        let live = LiveShape::Rectangle { w: 80.0, h: 30.0, radii: [10.0; 4], kinds: Default::default(), radii_relative: false, xf };
        let mut art = Node::path(d.alloc_id(), live.to_path(), look(RED));
        let NodeKind::Path { live: slot, .. } = &mut art.kind else { panic!("a path") };
        *slot = Some(Box::new(live));
        let src = dir.file(&format!("{kind}.vectorcraft"));
        write_with_effect(&src, d, art, kind);
        let shown = live_art_placed_by(&src, Affine::scale_non_uniform(4.0, 1.0));
        // The width and height of each of the four corner arcs, which follow every other anchor.
        let mut corners = vec![];
        shown.walk(&mut |n| {
            assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }), "{kind}: an instance is left");
            let NodeKind::Path { path, .. } = &n.kind else { return };
            let at: Vec<_> = path.subpaths[0].anchors.iter().map(|a| a.p).collect();
            if at.len() == 8 {
                corners.extend([(1, 2), (3, 4), (5, 6), (7, 0)].map(|(i, j)| ((at[j].x - at[i].x).abs(), (at[j].y - at[i].y).abs())));
            }
        });
        let stretched = |(w, h): &(f64, f64)| (w - 40.0).abs() < 1e-6 && (h - 10.0).abs() < 1e-6;
        assert!(corners.len() == 4 && corners.iter().all(stretched), "{kind}: {corners:?}");
    }
}

/// `d` with a symbol named `Shaded`, a rectangle from 50 to 90 pt across whose art has a shadow,
/// and an instance of it.
fn shaded_instance(d: &mut Document) -> Node {
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 10.0, 90.0, 40.0)), look(RED));
    let params = json!({"x": 5, "y": 5, "blur": 5});
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Shaded".into(), art: Arc::new(art) });
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Shaded".into(), xf: craft_geom::Affine::IDENTITY })
}

/// The art that live evaluation gives in place of a symbol instance keeps the instance's
/// attributes, which SVG export writes: its URL, classes and data.
#[test]
fn symbols_given_as_their_art_in_live_art_keep_their_attributes() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-symbol-attributes");
    let mut d = Document::new(100.0, 50.0);
    let mut linked = shaded_instance(&mut d);
    linked.edit_attrs(|a| {
        a.url = "https://example.com/part".into();
        a.classes = vec!["part".into()];
        a.data = vec![("pivot".into(), "1,2".into())];
    });
    let want = linked.extras().attrs.clone();
    let src = dir.file("linked.vectorcraft");
    write_with_effect(&src, d, linked, "path");
    let mut found = vec![];
    live_art_placed_by(&src, craft_geom::Affine::scale(1.6)).walk(&mut |n| {
        assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }), "an instance is left");
        if n.url().is_some() {
            found.push(n.extras().attrs.clone());
        }
    });
    assert_eq!(found, [want]);
}

/// The art that live evaluation gives in place of a symbol instance takes its effects without its
/// Pathfinder effect, which does nothing on an instance and would unite the art.
#[test]
fn symbols_given_as_their_art_in_live_art_leave_out_the_instances_pathfinder_effect() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-symbol-pathfinder");
    let mut d = Document::new(100.0, 50.0);
    let mut instance = shaded_instance(&mut d);
    for (id, params) in [("pathfinder.add", json!({})), ("distort.transform", json!({"moveH": 5}))] {
        instance.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
    }
    let src = dir.file("pathfinder.vectorcraft");
    write_with_effect(&src, d, instance, "path");
    let mut found = vec![];
    live_art_placed_by(&src, craft_geom::Affine::scale(1.6)).walk(&mut |n| {
        assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }), "an instance is left");
        found.extend(n.appearance.effects.iter().map(|e| e.id.clone()));
    });
    assert_eq!(found, ["distort.transform", "stylize.dropShadow"]);
}

/// The art that live evaluation gives in place of a symbol instance combines with the objects
/// around it as the instance does, by its shape mode in a compound shape. Under a Pathfinder
/// effect, the art's effects follow the placement and the pieces take the opacity of the instance
/// and the groups in its art. The live art keeps its group opacity for drawing together.
#[test]
fn symbols_given_as_their_art_in_live_art_combine_as_their_instances_do() {
    use vectorcraft_render::effects;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-symbol-combined");
    let placed = craft_geom::Affine::scale(1.6);

    let mut d = Document::new(100.0, 50.0);
    let back = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look(BLUE));
    let mut front = shaded_instance(&mut d);
    front.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
    let mut shape = Node::group(d.alloc_id(), vec![Arc::new(back), Arc::new(front)]);
    shape.extras_mut().compound_shape = true;
    let src = dir.file("compound.vectorcraft");
    write_with_effect(&src, d, shape, "path");
    let mut widths = vec![];
    live_art_placed_by(&src, placed).walk(&mut |n| {
        if let Some(area) = effects::compound_shape_area(None, n, None) {
            widths.push(area.bounds().unwrap().width());
        }
    });
    // The front 40 pt of 80 pt are taken away.
    assert!(widths.len() == 1 && (widths[0] - 64.0).abs() < 0.1, "{widths:?}");

    for faded in ["nothing", "instance", "group"] {
        let mut d = Document::new(100.0, 50.0);
        let mut instance = shaded_instance(&mut d);
        if faded == "instance" {
            instance.opacity = 0.5;
        }
        if faded == "group" {
            let mut art = Node::group(d.alloc_id(), vec![d.symbols[0].art.clone()]);
            art.opacity = 0.5;
            d.symbols[0].art = Arc::new(art);
        }
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
        let src = dir.file(&format!("pathfinder-{faded}.vectorcraft"));
        write_with_effect(&src, d, group, "path");
        let mut opacities = vec![];
        let mut shadows = vec![];
        let mut pieces = vec![];
        live_art_placed_by(&src, placed).walk(&mut |n| {
            assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }), "{faded}");
            if let Some(children) = effects::pathfinder_children(None, n, None) {
                pieces.extend(children.iter().map(|c| c.opacity));
            }
            if matches!(n.kind, NodeKind::Group { .. }) && n.opacity != 1.0 {
                opacities.push(n.opacity);
            }
            for e in &n.appearance.effects {
                if e.id == "stylize.dropShadow" {
                    shadows.push(e.params["x"].as_f64().unwrap());
                }
            }
        });
        if faded == "nothing" {
            assert!(opacities.is_empty());
            assert_eq!(pieces, [1.0]);
        } else {
            assert_eq!(opacities, [0.5], "{faded}");
            assert_eq!(pieces, [0.5], "{faded}");
        }
        assert!(shadows.len() == 1 && (shadows[0] - 8.0).abs() < 1e-6, "{faded}: {shadows:?}");
    }
}

/// Expand Envelope stores the art given in place of a symbol instance. Under a Pathfinder effect
/// its pieces keep the instance's opacity after the document is saved and opened again.
#[test]
fn expanded_symbol_art_keeps_the_opacity_of_its_pieces_in_a_saved_file() {
    use vectorcraft_render::effects;

    fn pieces(doc: &Document) -> Vec<f32> {
        let mut out = vec![];
        doc.walk(|n| out.extend(effects::pathfinder_children(None, n, None).into_iter().flatten().map(|c| c.opacity)));
        out
    }

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-expanded-symbol-art");
    let mut d = Document::new(100.0, 50.0);
    let mut instance = shaded_instance(&mut d);
    instance.opacity = 0.5;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
    let src = dir.file("pathfinder.vectorcraft");
    write_with_effect(&src, d, group, "path");

    let mut s = session();
    let id = place(&mut s, &src);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.scale", &json!({"sx": 160})).unwrap();
    s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
    // The Pathfinder effect stays on the bent art.
    s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
    s.execute("object.envelope.expand", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(!doc.has_placed());
    assert_eq!(pieces(doc), [0.5], "expanded");
    let saved = vectorcraft_format::load(&vectorcraft_format::save_file(doc)).unwrap();
    assert_eq!(pieces(&saved), [0.5], "saved and opened again");
}

/// The document after Expand Envelope on a placed file, scaled to 200% and turned by `angle`, that holds
/// a red 10 × 50 pt rectangle with a Transform effect of `params`.
fn expanded_transform_effect(dir: &Folder, params: &Value, angle: f64) -> Arc<Document> {
    let mut d = Document::new(100.0, 50.0);
    let mut art = rect(502, 0.0, 10.0, look(RED));
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: params.clone(), visible: true });
    d.raise_next_id(1000);
    let src = dir.file("transform.vectorcraft");
    write_with_effect(&src, d, art, "path");

    let mut s = session();
    let id = place(&mut s, &src);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    s.execute("object.rotate", &json!({"angle": angle})).unwrap();
    s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
    s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
    s.execute("object.envelope.expand", &json!({})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    assert!(!doc.has_placed());
    doc
}

/// The params of every effect on the objects of `doc`.
fn effect_params(doc: &Document) -> Vec<Value> {
    let mut effects = vec![];
    doc.walk(|n| effects.extend(n.appearance.effects.iter().map(|e| e.params.clone())));
    effects
}

/// A Transform effect that Expand Envelope leaves live on the art of a turned placed document shows
/// its move in the values that can be edited, with Random on and for a move over the longest one.
#[test]
fn expanded_placed_art_shows_the_moves_of_its_transform_effects() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-expanded-transform");
    // Placing takes only the art that draws on the artboard. With a copy, the object stays there and
    // the copy takes the long move. A scale of one axis stays live only at quarter turns.
    let scaled = json!({"moveH": 80, "scaleH": 150, "random": true});
    let (turned, long) = (json!({"moveH": 80, "rotate": 40, "random": true}), json!({"moveH": 1.0e7, "copies": 1}));
    for (params, angles) in [(scaled, &[90.0_f64][..]), (turned, &[30.0, 90.0]), (long, &[30.0, 90.0])] {
        for &angle in angles {
            let effects = effect_params(&expanded_transform_effect(&dir, &params, angle));
            let [e] = effects.as_slice() else { panic!("{params}, turned by {angle}: one effect stays: {effects:?}") };
            for hidden in ["moveMap", "scaleSharesSwapped"] {
                assert!(e.get(hidden).is_none(), "turned by {angle}: {e} has {hidden}");
            }
            // The turn of the random effect has a reference point, which the bounds of turned art miss.
            assert_eq!(e.get("referenceMap").is_some(), params["random"] == true && angle == 30.0, "turned by {angle}: {e}");
            let (h, v) = (e["moveH"].as_f64().unwrap().abs(), e["moveV"].as_f64().unwrap().abs());
            let (sin, cos) = angle.to_radians().sin_cos();
            let across = (h * sin - v * cos).abs();
            assert!(h.max(v) > 0.0 && across < 1e-6 * h.max(v), "turned by {angle}: {e} does not move along the turned axis");
            // Enlarged, the long move is past the longest one: its longer part becomes that long.
            assert!(params["random"] == true || (h.max(v) - 1.0e7).abs() < 1.0, "turned by {angle}: {e} is not shortened to the longest move");
        }
    }
}

/// A Transform effect that scales one axis needs a skew on art turned by 30°, which the effect does
/// not have: Expand Envelope gives the shape that the effect draws in the file, turned.
#[test]
fn expanded_placed_art_keeps_the_shape_of_a_scale_that_a_turn_would_skew() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-expanded-scale");
    let doc = expanded_transform_effect(&dir, &json!({"scaleH": 150}), 30.0);
    assert_eq!(effect_params(&doc), Vec::<Value>::new());
    let mut paths = vec![];
    doc.walk(|n| paths.extend(n.path_data().filter(|_| n.appearance.fill().is_some_and(|f| !f.paint.is_none())).cloned()));
    let [path] = paths.as_slice() else { panic!("one filled path: {paths:?}") };
    let [outline] = path.subpaths.as_slice() else { panic!("one outline: {path:?}") };
    let (sin, cos) = 30.0_f64.to_radians().sin_cos();
    // The lengths of the sides along and across the turned axis.
    let (mut along, mut across) = (0.0, 0.0);
    for (i, a) in outline.anchors.iter().enumerate() {
        let side = outline.anchors[(i + 1) % outline.anchors.len()].p - a.p;
        let (x, y) = (side.x.abs(), side.y.abs());
        if (x * sin - y * cos).abs() < 1e-6 {
            along += side.hypot();
        } else {
            assert!((x * cos - y * sin).abs() < 1e-6, "a side is skewed: {side:?}");
            across += side.hypot();
        }
    }
    // Twice the size of the file's rectangle, 10 pt wide before the effect and 50 pt high.
    assert!((along - 60.0).abs() < 1e-6 && (across - 200.0).abs() < 1e-6, "{along} along, {across} across");
}

/// The effects on the path of type, and on that path's fill, take the scale of the placement.
#[test]
fn type_path_effects_follow_the_placement_in_live_art() {
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-type-path");
    for row in [false, true] {
        let mut d = Document::new(100.0, 50.0);
        let style = CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), ..Default::default() };
        let mut text = TextObject::point(craft_geom::Point::ZERO, "H", style);
        text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)) };
        let mut ap = look(RED);
        let shadow = vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({"x": 5, "y": 10, "blur": 5}), visible: true };
        if row {
            ap.items[0].effects_mut().push(shadow);
            ap.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 5, "rotate": 30}), visible: true });
        } else {
            ap.effects.push(shadow);
        }
        text.type_path_paint = Some(Box::new(ap));
        let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let src = dir.file(&format!("frame-{row}.vectorcraft"));
        write_with_effect(&src, d, art, "path");
        let shown = live_art_placed_by(&src, craft_geom::Affine::scale(1.6));
        let mut found = vec![];
        shown.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                let ap = t.type_path_paint.as_deref().unwrap();
                for e in ap.effects.iter().chain(ap.items.iter().flat_map(|i| i.effects())) {
                    if e.id == "stylize.dropShadow" {
                        found.push(["x", "y", "blur"].map(|k| e.params[k].as_f64().unwrap()));
                    } else if e.id == "distort.transform" {
                        assert!((e.params["moveH"].as_f64().unwrap() - 8.0).abs() < 1e-6);
                    }
                }
            }
        });
        assert!(found.len() == 1 && found[0].iter().zip([8.0, 16.0, 8.0]).all(|(got, want)| (got - want).abs() < 1e-6), "{found:?}");
    }
}

/// A pattern that an instance of a dynamic symbol puts on the symbol's art takes the scale of the
/// placement, and another instance keeps the fill of the symbol.
#[test]
fn pattern_overrides_on_symbols_follow_the_placement_in_live_art() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-live-pattern-override");
    for nested in [false, true] {
        let mut d = Document::new(100.0, 50.0);
        let tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), look(BLUE));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]));
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look(RED));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Dynamic".into(), art: Arc::new(art) });
        let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dynamic".into(), xf: craft_geom::Affine::IDENTITY });
        inst.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride {
            fill: Some(Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY }),
            ..Default::default()
        });
        let plain = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dynamic".into(), xf: craft_geom::Affine::IDENTITY });
        let art = Node::group(d.alloc_id(), vec![Arc::new(inst), Arc::new(plain)]);
        let src = dir.file(&format!("override-{nested}.vectorcraft"));
        write_with_effect(&src, d, art, if nested { "symbol" } else { "path" });
        let shown = live_art_placed_by(&src, craft_geom::Affine::scale(1.6));
        let mut found = vec![];
        let mut solid = false;
        shown.walk(&mut |n| {
            assert!(!matches!(n.kind, NodeKind::SymbolInstance { .. }));
            if let Some(Paint::Pattern { xf, .. }) = n.appearance.fill().map(|f| &f.paint) {
                found.push(xf.as_coeffs()[0]);
            }
            if matches!(n.kind, NodeKind::Path { .. }) {
                solid |= n.appearance.fill_paint() == look(RED).fill_paint();
            }
        });
        assert!(found.len() == 1 && (found[0] - 1.6).abs() < 1e-6, "{found:?}");
        assert!(solid);
    }
}

/// A symbol instance in an opacity mask of a placed file, on an object or in a symbol's art, masks
/// flattened art as it does the canvas: a 10 pt stroke in its art shows 16 pt at 160%.
#[test]
fn flattening_scales_the_symbols_in_a_placed_documents_opacity_masks() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-placed-mask-symbols");
    for kind in ["path", "symbol"] {
        let mut d = Document::new(100.0, 50.0);
        let outline = Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 10.0);
        let frame = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 10.0, 80.0, 40.0)), outline);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Frame".into(), art: Arc::new(frame) });
        let shown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Frame".into(), xf: craft_geom::Affine::IDENTITY });
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(RED));
        art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shown, true)));
        let src = dir.file(&format!("{kind}.vectorcraft"));
        write_with_effect(&src, d, art, kind);
        let mut s = session();
        let id = place(&mut s, &src);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.scale", &json!({"sx": 160})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("transparency.set", &json!({"ids": [group], "opacity": 80})).unwrap();
        let before = picture(&s);
        s.execute("object.flattenTransparency", &json!({"ids": [group], "balance": 100, "preserveAlpha": false, "antiAlias": false})).unwrap();
        let after = picture(&s);
        assert!(!s.doc().unwrap().doc.has_placed());
        // The stroke's left side runs along x 152, from x 144 to 160.
        for (what, picture) in [("canvas", &before), ("flattened", &after)] {
            let [outside, inside, hole] = [142, 145, 162].map(|x| picture_at(picture, x, 150));
            assert!(near(outside, [255; 3]) && inside[1] < 100 && near(hole, [255; 3]), "{kind}, {what}: {outside:?}, {inside:?}, {hole:?}");
        }
        let share = changed(&before, &after);
        assert!(share < 0.005, "{kind}: {share} of the picture changed");
    }
}

/// Expand, Embed and placing without Link keep the unlinked opacity masks of a file's art over the art.
#[test]
fn editable_copies_of_a_placed_document_keep_unlinked_opacity_masks_over_their_art() {
    let dir = Folder::new("placed-expand-unlinked-mask");
    for kind in ["path", "symbol"] {
        let src = dir.file(&format!("masked-{kind}.vectorcraft"));
        unlinked_mask_source(&src, kind);
        editable_copies_look_as_placed(&src);
        let mut s = session();
        s.execute("file.place", &json!({"path": src, "link": false, "at": [200, 150]})).unwrap();
        assert!(!s.doc().unwrap().doc.has_placed());
        let after = picture(&s);
        let (shown, masked) = (picture_at(&after, 170, 150), picture_at(&after, 230, 150));
        assert!(near(shown, RED) && near(masked, [255; 3]), "{kind} placed without Link: {shown:?}, {masked:?}");
    }
}

/// Expanding and embedding the 100×50 document at `src`, placed at 160%, keep the picture, which
/// shows red at the left and white at the right. Returns the picture as placed, expanded and embedded.
fn editable_copies_look_as_placed(src: &str) -> [Vec<u8>; 3] {
    let [(linked, expanded), (_, embedded)] = ["object.expand", "links.embed"].map(|command| {
        let mut s = session();
        let id = place(&mut s, src);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.scale", &json!({"sx": 160})).unwrap();
        let before = picture(&s);
        let (shown, masked) = (picture_at(&before, 160, 150), picture_at(&before, 230, 150));
        assert!(near(shown, RED) && near(masked, [255; 3]), "{src}, {command}: {shown:?}, {masked:?}");
        s.execute(command, &json!({"ids": [id.0]})).unwrap();
        assert!(!s.doc().unwrap().doc.has_placed());
        let after = picture(&s);
        let share = changed(&before, &after);
        assert!(share < 0.005, "{src}, {command}: {share} of the picture changed");
        (before, after)
    });
    [linked, expanded, embedded]
}

/// Expand, Embed and placing without Link draw the strokes, pattern tiles and effects in the art of
/// a file's symbols, nested ones included, at the size and place of the art.
#[test]
fn editable_copies_of_a_placed_document_place_the_art_of_its_symbols() {
    let dir = Folder::new("placed-expand-symbol-art");
    let src = dir.file("symbols.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    let mut rect = |r: Rect, look: Appearance| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), look));
    let stripe = rect(Rect::new(0.0, 0.0, 3.0, 8.0), look(BLUE));
    let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
    let framed = rect(
        Rect::new(10.0, 10.0, 60.0, 40.0),
        Appearance::basic(Paint::Pattern { pattern: "Stripes".into(), xf: craft_geom::Affine::IDENTITY }, red, 6.0),
    );
    // Drawn 10 pt to the right of its path, over the part of the page at x 20 to 40.
    let mut moved = look(RED);
    moved.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
    let moved = rect(Rect::new(10.0, 15.0, 30.0, 35.0), moved);
    let mut stripes = vectorcraft_doc::PatternDef::new("Stripes", vec![stripe]);
    stripes.tile = Rect::new(0.0, 0.0, 8.0, 8.0);
    d.patterns.push(stripes);
    let art = Node::group(d.alloc_id(), vec![framed, moved]);
    let mut shown = art;
    for name in ["Inner", "Outer"] {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(shown) });
        shown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY });
    }
    d.insert(Some(d.layers[0].id), 0, shown).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    let [linked, expanded, embedded] = editable_copies_look_as_placed(&src);
    // The same placement as 160% around (200, 150), and a second one that shares its symbols.
    let mut s = session();
    let p = json!({"path": src, "link": false, "rect": [120, 110, 160, 80]});
    s.execute("file.place", &p).unwrap();
    let unlinked = picture(&s);
    let share = changed(&linked, &unlinked);
    assert!(share < 0.005, "placing without Link: {share} of the picture changed");
    // The stroke's left side covers x 131.2 to 140.8, and 133 to 139 at 6 pt. The moved rectangle
    // covers x 152 to 184, and 146 to 178 when it moves 10 pt. The stripes between them are not red.
    for (what, picture) in [("linked", &linked), ("expanded", &expanded), ("embedded", &embedded), ("without Link", &unlinked)] {
        let colors = [132, 139, 148, 181].map(|x| picture_at(picture, x, 150));
        assert_eq!(colors.map(|c| near(c, RED)), [true, true, false, true], "{what}: {colors:?}");
    }
    s.execute("file.place", &p).unwrap();
    let mut names: Vec<&str> = s.doc().unwrap().doc.symbols.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Inner", "Outer"]);
}

/// Expand and Embed keep the region that a turned placed document clips to: its frame, not the
/// smaller shapes of its art, which the copy keeps. The document is placed at the bounds of its
/// art, two 10 pt squares at opposite corners of a 40 pt box. The copy of one that is clipped stays
/// a plain group.
#[test]
fn editable_copies_of_a_clipping_placed_document_clip_by_its_frame() {
    use craft_geom::{Affine, Point, Shape};
    let dir = Folder::new("placed-expand-clip-frame");
    let src = dir.file("corners.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    let layer = d.layers[0].id;
    for (i, r) in [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(30.0, 30.0, 40.0, 40.0)].into_iter().enumerate() {
        let id = d.alloc_id();
        d.insert(Some(layer), i, Node::path(id, shapes::rectangle(r), look(RED))).unwrap();
    }
    write(&src, &vectorcraft_format::save_file(&d));
    for command in ["object.expand", "links.embed"] {
        for how in ["alone", "in a group", "of a layer"] {
            let mut s = session();
            let [clip, shown] = [(); 2].map(|()| {
                let r = s.execute("file.place", &json!({"path": src, "crop": "bounding", "at": [200, 150]})).unwrap();
                NodeId(r["ids"][0].as_u64().unwrap())
            });
            let holder = s
                .edit("Clip", |d, sel| {
                    let layer = d.layers[0].id;
                    let mut turned = (*d.remove(clip)?).clone();
                    turned.transform(Affine::rotate_about(0.4, Point::new(200.0, 150.0)), false);
                    if how == "of a layer" {
                        d.insert(Some(layer), 0, turned)?;
                        d.node_mut(layer).unwrap().set_clips(true);
                        sel.set([clip, shown]);
                        return Ok(layer);
                    }
                    if how == "in a group" {
                        turned = Node::group(d.alloc_id(), vec![turned.into()]);
                    }
                    let clipped = d.remove(shown)?;
                    let mut group = Node::group(d.alloc_id(), vec![turned.into(), clipped]);
                    group.set_clips(true);
                    let id = d.insert(Some(layer), 0, group)?;
                    sel.set([id]);
                    Ok(id)
                })
                .unwrap();
            let region = |s: &Session| {
                let doc = &s.doc().unwrap().doc;
                let path = &doc.node(holder).unwrap().children().unwrap()[0];
                vectorcraft_render::effects::clip_outline(path).unwrap().0
            };
            let before = region(&s);
            assert!((before.area().abs() - 1600.0).abs() < 1.0, "{command}, {how}: the frame clips, {}", before.area());
            s.execute(command, &json!({"ids": [clip.0, shown.0]})).unwrap();
            let after = region(&s);
            assert!((after.area().abs() - 1600.0).abs() < 1.0, "{command}, {how}: {}", after.area());
            let (a, b) = (before.bounding_box(), after.bounding_box());
            assert!((a.origin() - b.origin()).hypot() < 0.01 && (a.size() - b.size()).to_vec2().hypot() < 0.01, "{command}, {how}: {a:?}, {b:?}");
            let doc = &s.doc().unwrap().doc;
            assert!(!doc.has_placed(), "{command}, {how}");
            let squares = |id: NodeId| {
                let mut n = 0;
                doc.node(id)
                    .unwrap()
                    .walk(&mut |c| n += usize::from(c.path_data().is_some() && c.appearance.fill().is_some_and(|f| !f.paint.is_none())));
                n
            };
            assert_eq!((squares(clip), squares(shown)), (2, 2), "{command}, {how}: the art stays editable");
            assert!(doc.node(clip).unwrap().clips() && !doc.node(shown).unwrap().clips(), "{command}, {how}");
        }
    }
}

/// Expand keeps the steps of a blend between placed documents where the canvas draws them: each is
/// a turned copy of the art of the nearer key, not a shape between the two keys' paths, and has the
/// full size of the placed document.
#[test]
fn expanding_a_blend_of_turned_placed_documents_keeps_its_steps() {
    let dir = Folder::new("placed-expand-blend");
    for grouped in [false, true] {
        let mut s = session();
        let blend = blend_of_placed(&mut s, &dir, grouped);
        let drawn = vectorcraft_render::expand_live(s.doc().unwrap().doc.node(blend).unwrap());
        assert_eq!(drawn.len(), 6, "grouped {grouped}");
        s.select(|_, sel| sel.set([blend])).unwrap();
        s.execute("object.expand", &json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(!doc.has_placed(), "grouped {grouped}");
        let steps = doc.node(blend).unwrap().children().unwrap();
        assert_eq!(steps.len(), drawn.len(), "grouped {grouped}");
        let fills = |n: &Node| {
            let mut fills = vec![];
            n.walk(&mut |c| fills.extend(c.path_data().and(c.appearance.fill()).map(|f| f.paint.clone()).filter(|p| !p.is_none())));
            fills
        };
        let (blue, red) = (fills(&steps[0]), fills(&steps[5]));
        assert!(blue.len() == 1 && red.len() == 1 && blue != red, "{blue:?}, {red:?}");
        for (i, (step, drawn)) in steps.iter().zip(&drawn).enumerate() {
            let (a, b) = (step.geometric_bounds().unwrap(), drawn.geometric_bounds().unwrap());
            assert!(
                (a.origin() - b.origin()).hypot() < 0.01 && (a.size() - b.size()).to_vec2().hypot() < 0.01,
                "step {i}, grouped {grouped}: {a:?}, {b:?}"
            );
            assert_eq!(&fills(step), if i < 3 { &blue } else { &red }, "step {i}, grouped {grouped}");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        let undone = s.doc().unwrap().doc.node(blend).unwrap();
        assert!(matches!(undone.kind, NodeKind::Blend { .. }), "one undo restores the blend, grouped {grouped}");
    }
}

/// The symbol instances in the art of blended placed documents stay instances, as those in other
/// blends do. The instance in the art of a placed document outside the blend becomes its art.
#[test]
fn expanding_a_blend_of_placed_documents_keeps_its_symbol_instances() {
    let dir = Folder::new("placed-expand-blend-symbols");
    let src = dir.file("badge.vectorcraft");
    star_source(&src, "star");
    let mut s = session();
    let [a, b, alone] = [100, 200, 300].map(|x| {
        let r = s.execute("file.place", &json!({"path": src, "at": [x, 150]})).unwrap();
        NodeId(r["ids"][0].as_u64().unwrap())
    });
    let r = s.execute("object.blend.make", &json!({"ids": [a.0, b.0], "steps": 1})).unwrap();
    let blend = NodeId(r["id"].as_u64().unwrap());
    s.select(|_, sel| sel.set([blend, alone])).unwrap();
    s.execute("object.expand", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(!doc.has_placed());
    let instances = |id: NodeId| {
        let mut n = 0;
        doc.node(id).unwrap().walk(&mut |c| n += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. })));
        n
    };
    assert_eq!((instances(blend), instances(alone)), (3, 0));
    assert_eq!(doc.symbols.len(), 1, "every copy uses one symbol");
}

/// The steps of an expanded blend between placed documents of two sizes draw the strokes and pattern
/// tiles in the art of the file's symbols as the canvas draws them in the blend.
#[test]
fn expanding_a_blend_of_placed_documents_places_the_art_of_its_symbols_in_each_step() {
    let dir = Folder::new("placed-expand-blend-symbol-art");
    let src = dir.file("symbols.vectorcraft");
    let mut d = Document::new(200.0, 100.0);
    let mut rect = |r: Rect, look: Appearance| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), look));
    let solid = |c: [u8; 3]| Paint::solid(Color::rgb8(c[0], c[1], c[2]));
    // The stroke covers x 20 to 40 at the left side of the frame.
    let frame = rect(Rect::new(30.0, 30.0, 100.0, 70.0), Appearance::basic(solid(BLUE), solid(RED), 20.0));
    let tiles = Paint::Pattern { pattern: "Stripes".into(), xf: craft_geom::Affine::IDENTITY };
    let tiled = rect(Rect::new(130.0, 20.0, 190.0, 80.0), Appearance::basic(tiles, Paint::None, 0.0));
    let mut stripes = vectorcraft_doc::PatternDef::new("Stripes", vec![rect(Rect::new(0.0, 0.0, 20.0, 40.0), look(BLUE))]);
    stripes.tile = Rect::new(0.0, 0.0, 40.0, 40.0);
    d.patterns.push(stripes);
    for (i, (name, art)) in [("Frame", frame), ("Tiled", tiled)].into_iter().enumerate() {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art });
        let shown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY });
        d.insert(Some(d.layers[0].id), i, shown).unwrap();
    }
    write(&src, &vectorcraft_format::save_file(&d));

    let mut s = session();
    let keys = [[50, 135, 60, 30], [240, 120, 120, 60]].map(|rect| {
        let r = s.execute("file.place", &json!({"path": src, "rect": rect})).unwrap();
        r["ids"][0].as_u64().unwrap()
    });
    let r = s.execute("object.blend.make", &json!({"ids": keys, "steps": 1})).unwrap();
    let blend = NodeId(r["id"].as_u64().unwrap());
    // How the canvas places the file in each step.
    let mut placements = vec![];
    for step in vectorcraft_render::expand_live(s.doc().unwrap().doc.node(blend).unwrap()) {
        step.walk(&mut |n| {
            if let NodeKind::PlacedDocument(p) = &n.kind {
                placements.push(p.art_xf(Rect::new(0.0, 0.0, 200.0, 100.0)).unwrap());
            }
        });
    }
    let scales: Vec<f64> = placements.iter().map(|m| m.determinant().sqrt()).collect();
    assert!(scales.len() == 3 && scales[0] < scales[1] && scales[1] < scales[2], "{scales:?}");
    let before = picture(&s);
    s.select(|_, sel| sel.set([blend])).unwrap();
    s.execute("object.expand", &json!({})).unwrap();
    let after = picture(&s);

    let doc = &s.doc().unwrap().doc;
    let steps = doc.node(blend).unwrap().children().unwrap();
    assert_eq!(steps.len(), 3);
    for (i, (step, m)) in steps.iter().zip(&placements).enumerate() {
        let mut shown = vec![];
        step.walk(&mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                shown.push((symbol.clone(), n.art_stroke_scale()));
            }
        });
        assert_eq!(shown.len(), 2, "step {i}: {shown:?}");
        assert_eq!(shown[0].0, "Frame", "step {i}");
        assert!((shown[0].1 - scales[i]).abs() < 1e-9, "step {i}: {shown:?}, {scales:?}");
        let tiled = doc.symbols.iter().find(|s| s.name == shown[1].0).unwrap();
        let Paint::Pattern { xf, .. } = &tiled.art.appearance.fill().unwrap().paint else { panic!("step {i}: the tiles stay tiles") };
        for (a, b) in xf.as_coeffs().into_iter().zip(m.as_coeffs()) {
            assert!((a - b).abs() < 1e-9, "step {i}: {xf:?}, {m:?}");
        }
        // Inside the stroke, and inside the frame next to it.
        for (x, want) in [(36.0, RED), (44.0, BLUE)] {
            let at = *m * craft_geom::Point::new(x, 50.0);
            for (what, picture) in [("the blend", &before), ("the steps", &after)] {
                let color = picture_at(picture, at.x as usize, at.y as usize);
                assert!(near(color, want), "step {i}, {what} at {at:?}: {color:?}");
            }
        }
    }
    let mut names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Frame", "Tiled", "Tiled 2", "Tiled 3"], "the steps share the frame");
    let share = changed(&before, &after);
    assert!(share < 0.005, "{share} of the picture changed");
}

/// The definitions for the symbols of a file count toward one limit for a blend that is selected and
/// one in the art of a selected symbol instance, which Expand reaches later.
#[test]
fn expand_limits_the_symbol_definitions_of_all_its_copies_of_a_file() {
    let dir = Folder::new("placed-expand-definition-limit");
    let src = dir.file("tiles.vectorcraft");
    let mut d = Document::new(40.0, 20.0);
    let stripe = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 10.0)), look(BLUE));
    let mut stripes = vectorcraft_doc::PatternDef::new("Stripes", vec![stripe.into()]);
    stripes.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    d.patterns.push(stripes);
    for (i, name) in ["A", "B", "C"].into_iter().enumerate() {
        let tiles = Paint::Pattern { pattern: "Stripes".into(), xf: craft_geom::Affine::IDENTITY };
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(tiles, Paint::None, 0.0));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: art.into() });
        let shown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY });
        d.insert(Some(d.layers[0].id), i, shown).unwrap();
    }
    write(&src, &vectorcraft_format::save_file(&d));

    // Each blend shows the file at 802 places, which takes 2,406 definitions.
    let mut s = session();
    let [direct, inside] = [100, 300].map(|y| {
        let keys = [100, 500].map(|x| s.execute("file.place", &json!({"path": src, "at": [x, y]})).unwrap()["ids"][0].as_u64().unwrap());
        let blend = s.execute("object.blend.make", &json!({"ids": keys, "steps": 800})).unwrap();
        NodeId(blend["id"].as_u64().unwrap())
    });
    let shown = s
        .edit("Symbol", |d, _| {
            let art = d.remove(inside)?;
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Blend".into(), art });
            let shown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Blend".into(), xf: craft_geom::Affine::IDENTITY });
            Ok(d.insert(Some(d.layers[0].id), usize::MAX, shown)?)
        })
        .unwrap();
    let options = json!({"fill": false, "stroke": false});
    s.select(|_, sel| sel.set([direct, shown])).unwrap();
    let error = s.execute("object.expand", &options).unwrap_err().to_string();
    assert!(error.contains("a blend with fewer steps"), "{error}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.symbols.len(), 1);
    assert!(matches!(doc.node(direct).unwrap().kind, NodeKind::Blend { .. }));
    assert!(matches!(doc.node(shown).unwrap().kind, NodeKind::SymbolInstance { .. }));

    s.select(|_, sel| sel.set([shown])).unwrap();
    s.execute("object.expand", &options).unwrap();
    assert_eq!(s.doc().unwrap().doc.symbols.len(), 1 + 3 * 802);
}

/// Expand Envelope keeps the region that an envelope of placed documents clips to: their bent
/// frames, not the smaller shapes of their art, which the copy keeps. In an envelope that is clipped,
/// the art gets no clip. Expand Compound Shape takes the frame of a placed document from the area.
#[test]
fn expanding_an_envelope_or_compound_shape_that_clips_keeps_the_frames_of_placed_documents() {
    use craft_geom::{Affine, Point, Shape};
    use vectorcraft_doc::live::EnvelopeKind;
    let dir = Folder::new("placed-expand-live-clip-frame");
    let src = dir.file("corners.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    let layer = d.layers[0].id;
    for (i, r) in [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(30.0, 30.0, 40.0, 40.0)].into_iter().enumerate() {
        let id = d.alloc_id();
        d.insert(Some(layer), i, Node::path(id, shapes::rectangle(r), look(RED))).unwrap();
    }
    write(&src, &vectorcraft_format::save_file(&d));
    // Clips `shown` by `clip`, both made from a placed document at 180 to 220 by 130 to 170, and
    // selects them. Gives the session, the clip group and the two objects.
    let clipped = |clip: &dyn Fn(&mut Document, Node) -> Node, shown: &dyn Fn(&mut Document, Node) -> Node| {
        let mut s = session();
        let placed = [(); 2].map(|()| {
            let r = s.execute("file.place", &json!({"path": src, "crop": "bounding", "at": [200, 150]})).unwrap();
            NodeId(r["ids"][0].as_u64().unwrap())
        });
        let ids = s
            .edit("Clip", |d, sel| {
                let layer = d.layers[0].id;
                let [a, b] = [(placed[0], clip), (placed[1], shown)].map(|(id, make)| {
                    let n = (*d.remove(id).unwrap()).clone();
                    make(d, n)
                });
                let made = [a.id, b.id];
                let mut group = Node::group(d.alloc_id(), vec![a.into(), b.into()]);
                group.set_clips(true);
                let id = d.insert(Some(layer), 0, group)?;
                sel.set(made);
                Ok([id, made[0], made[1]])
            })
            .unwrap();
        (s, ids)
    };
    let region = |s: &Session, holder: NodeId| {
        let doc = &s.doc().unwrap().doc;
        let path = &doc.node(holder).unwrap().children().unwrap()[0];
        vectorcraft_render::effects::clip_outline(path).unwrap().0
    };
    let same = |a: &craft_geom::BezPath, b: &craft_geom::BezPath, what: &str| {
        assert!((a.area().abs() - b.area().abs()).abs() < 2.0, "{what}: {}, {}", a.area(), b.area());
        let (a, b) = (a.bounding_box(), b.bounding_box());
        assert!((a.origin() - b.origin()).hypot() < 0.05 && (a.size() - b.size()).to_vec2().hypot() < 0.05, "{what}: {a:?}, {b:?}");
    };
    let envelope = |d: &mut Document, content: Node| {
        let kind = NodeKind::Envelope {
            content: vec![content.into()],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Default::default(),
        };
        Node::new(d.alloc_id(), kind)
    };
    // A blend of the document with a copy of it that is turned and moved.
    let blend = |d: &mut Document, n: Node| {
        let mut turned = d.reid(&n);
        turned.transform(Affine::translate((100.0, 0.0)) * Affine::rotate_about(0.4, Point::new(200.0, 150.0)), false);
        Node::new(d.alloc_id(), NodeKind::Blend { children: vec![n.into(), turned.into()], spec: Default::default() })
    };
    // A symbol instance beside the document adds nothing to the region and stays an instance.
    for (blended, effect, beside) in [(false, false, false), (true, false, false), (false, true, false), (false, false, true)] {
        let what = match (blended, effect, beside) {
            (true, _, _) => "an envelope of a blend",
            (_, true, _) => "an envelope of a document with an effect",
            (_, _, true) => "an envelope of a document and an instance",
            _ => "an envelope",
        };
        let clip = |d: &mut Document, mut n: Node| {
            if effect {
                let params = json!({"moveH": 30.0});
                n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            }
            let mut content = if blended { blend(d, n) } else { n };
            if beside {
                let art = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look(BLUE));
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: art.into() });
                let mark = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((195.0, 145.0)) });
                content = Node::group(d.alloc_id(), vec![content.into(), mark.into()]);
            }
            envelope(d, content)
        };
        let (mut s, [holder, clip, shown]) = clipped(&clip, &envelope);
        let before = region(&s, holder);
        assert!(before.area().abs() > 1200.0, "{what}: the bent frame clips, {}", before.area());
        s.execute("object.envelope.expand", &json!({})).unwrap();
        same(&region(&s, holder), &before, what);
        let doc = &s.doc().unwrap().doc;
        assert!(!doc.has_placed(), "{what}");
        let count = |id: NodeId, is: fn(&Node) -> bool| {
            let mut n = 0;
            doc.node(id).unwrap().walk(&mut |c| n += usize::from(is(c)));
            n
        };
        let red = |n: &Node| n.path_data().is_some() && n.appearance.fill().is_some_and(|f| !f.paint.is_none());
        assert!(count(clip, red) >= if blended { 4 } else { 2 }, "{what}: the art stays");
        let instances = count(clip, |n| matches!(n.kind, NodeKind::SymbolInstance { .. }));
        assert_eq!(instances, usize::from(beside), "{what}: the instance");
        assert_eq!((count(shown, red), count(shown, |n| n.clips())), (2, 0), "{what}: the clipped envelope");
    }

    // The placed document is taken from the left end of a rectangle, 200 to 300 by 130 to 170.
    let compound = |d: &mut Document, mut n: Node| {
        n.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
        let bar = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(200.0, 130.0, 300.0, 170.0)), look(BLUE));
        let mut shape = Node::group(d.alloc_id(), vec![bar.into(), n.into()]);
        shape.extras_mut().compound_shape = true;
        shape
    };
    let (mut s, [holder, clip, _]) = clipped(&compound, &|_, n| n);
    let before = region(&s, holder);
    assert!((before.area().abs() - 3200.0).abs() < 2.0, "a compound shape: {}", before.area());
    s.execute("object.compoundShape.expand", &json!({"ids": [clip.0]})).unwrap();
    same(&region(&s, holder), &before, "a compound shape");
}

/// The images, paths and placed documents of `doc`.
fn counts(doc: &Document) -> (usize, usize, usize) {
    let (mut images, mut paths, mut placed) = (0, 0, 0);
    doc.walk(|n| match n.kind {
        NodeKind::Image(_) => images += 1,
        NodeKind::Path { .. } => paths += 1,
        NodeKind::PlacedDocument(_) => placed += 1,
        _ => {}
    });
    (images, paths, placed)
}

/// A half-transparent blue rectangle over x from `x` to 260 of the placed art.
fn see_through_rect(s: &mut Session, x: f64) -> u64 {
    let id = s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 260.0 - x, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [id]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [id]})).unwrap();
    s.execute("transparency.set", &json!({"ids": [id], "opacity": 50})).unwrap();
    id
}

#[test]
fn flattening_a_linked_pdf_page_under_see_through_art_keeps_its_paths() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-flatten-pdf");
    let src = dir.file("flyer.pdf");
    pdf_source(&src, "pdf", &[RED], 0);
    let mut s = session();
    let id = place(&mut s, &src);
    let over = see_through_rect(&mut s, 200.0);
    let before = picture(&s);
    let ids = json!({"ids": [id.0, over]});
    // The Flattener Preview counts the same.
    let preview = s.execute("flattener.preview", &ids).unwrap();
    assert_eq!((preview["counts"]["allRasterized"].as_u64(), preview["counts"]["vectorRegions"].as_u64()), (Some(0), Some(3)), "{preview}");
    let r = s.execute("object.flattenTransparency", &ids).unwrap();
    assert_eq!((r["rasterized"].as_u64(), r["vector"].as_u64()), (Some(0), Some(3)), "{r}");
    assert_eq!(counts(&s.doc().unwrap().doc), (0, 3, 0));
    assert!(changed(&before, &picture(&s)) < 0.005);
    // One undo step brings the link back.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(placed(&s, id).link.path, src);
}

#[test]
fn flattening_rasterizes_only_the_complex_part_of_a_placed_documents_art() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-flatten-gradient");
    let src = dir.file("strips.vectorcraft");
    let gradient =
        vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient { kind: vectorcraft_color::GradientKind::Diamond, ..Default::default() });
    strips_source(&src, &[], &[Paint::solid(Color::rgb8(255, 0, 0)), Paint::Gradient(Box::new(gradient))], 1.0);
    let mut s = session();
    let id = place(&mut s, &src);
    // Over both strips.
    let over = see_through_rect(&mut s, 180.0);
    let before = picture(&s);
    let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0, over]})).unwrap();
    assert_eq!(r["rasterized"], 1, "{r}");
    let doc = &s.doc().unwrap().doc;
    let (images, paths, placed) = counts(doc);
    assert!(images == 1 && paths >= 2 && placed == 0, "{images} images, {paths} paths, {placed} placed documents");
    doc.walk(|n| {
        if matches!(n.kind, NodeKind::Image(_)) {
            let b = n.geometric_bounds().unwrap();
            assert!(b.x0 >= 195.0, "the solid strip stays out of the image: {b:?}");
        }
    });
    assert!(changed(&before, &picture(&s)) < 0.01);
}

#[test]
fn flattening_a_placed_document_keeps_its_links_to_swatches_that_agree() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-flatten-swatches");
    let src = dir.file("spot.vectorcraft");
    let spot = |name: &str, c: Color| vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(c), global: true, spot: true };
    let (gold, mint) = (Color::rgb8(200, 160, 30), Color::rgb8(60, 200, 150));
    let linked = |name: &str, color: Color| Paint::Solid { color, swatch: Some(name.into()), tint: 1.0 };
    strips_source(&src, &[spot("Gold", gold), spot("Mint", mint)], &[linked("Gold", gold), linked("Mint", mint)], 1.0);
    let mut s = session();
    // The document has a Mint of its own, of another color.
    let own = spot("Mint", Color::rgb8(0, 80, 0));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.push(own.clone());
    let id = place(&mut s, &src);
    let over = see_through_rect(&mut s, 240.0);
    let before = picture(&s);
    s.execute("object.flattenTransparency", &json!({"ids": [id.0, over]})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let mut links = vec![];
    doc.walk(|n| {
        for i in &n.appearance.items {
            if let Paint::Solid { swatch: Some(name), .. } = i.paint() {
                links.push(name.clone());
            }
        }
    });
    assert_eq!(links, ["Gold"], "the Mint strip keeps its color, unlinked");
    assert_eq!(doc.swatch("Gold"), Some(&spot("Gold", gold)), "the swatch joins the document");
    assert_eq!(doc.swatch("Mint"), Some(&own));
    assert!(changed(&before, &picture(&s)) < 0.005);
}

/// Flattening gives a swatch that only the placed file defines a private name for a while. A swatch
/// of the document that has such a name keeps its definition and the links of the document's art.
#[test]
fn flattening_a_placed_document_keeps_links_to_a_swatch_with_a_private_name() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-flatten-private-name");
    let spot = |name: &str, c: Color| vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(c), global: true, spot: true };
    let linked = |w: &vectorcraft_color::Swatch| match &w.paint {
        Paint::Solid { color, .. } => Paint::Solid { color: *color, swatch: Some(w.name.clone()), tint: 1.0 },
        paint => panic!("not a solid color: {paint:?}"),
    };
    let gold = spot("Gold", Color::rgb8(200, 160, 30));
    let src = dir.file("gold.vectorcraft");
    strips_source(&src, std::slice::from_ref(&gold), &[linked(&gold)], 1.0);
    for effect in [false, true] {
        let mut s = session();
        let id = place(&mut s, &src);
        let own = spot(&format!("placed:{}/swatch/Gold", placed(&s, id).key), Color::rgb8(0, 80, 0));
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.swatches.push(own.clone());
        let bar = d.alloc_id();
        let look = Appearance::basic(linked(&own), Paint::None, 0.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::path(bar, shapes::rectangle(Rect::new(160.0, 100.0, 260.0, 110.0)), look)).unwrap();
        if effect {
            s.execute("effect.apply", &json!({"ids": [id.0], "item": null, "effect": "distort.transform", "params": {"moveH": 10}})).unwrap();
        }
        // It covers the right part of the bar and of the placed document.
        let over = see_through_rect(&mut s, 240.0);
        s.execute("object.flattenTransparency", &json!({"ids": [bar.0, id.0, over], "balance": 100})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(!doc.has_placed(), "effect {effect}");
        let mut links = std::collections::BTreeSet::new();
        doc.walk(|n| {
            for i in &n.appearance.items {
                if let Paint::Solid { swatch: Some(name), .. } = i.paint() {
                    links.insert(name.clone());
                }
            }
        });
        assert_eq!(links, [gold.name.clone(), own.name.clone()].into(), "effect {effect}");
        assert_eq!(doc.swatch("Gold"), Some(&gold), "effect {effect}");
        assert_eq!(doc.swatch(&own.name), Some(&own), "effect {effect}");
    }
}

/// Art that a geometry effect or an envelope makes of a placed document keeps the links that the
/// placed document's own art keeps: to a swatch only the file defines, which joins the document,
/// and not to one the document defines differently. A Repeat, whose copies are placed documents,
/// gives the same links.
#[test]
fn flattening_a_reshaped_placed_document_keeps_its_links_to_swatches_that_agree() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-flatten-reshaped-swatches");
    let spot = |name: &str, c: Color| vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(c), global: true, spot: true };
    let (gold, mint) = (Color::rgb8(200, 160, 30), Color::rgb8(60, 200, 150));
    let kinds = ["path", "symbol"];
    let made = ["own effect", "group effect", "envelope", "repeat"];
    let mut flattened = std::collections::BTreeMap::new();
    for ((kind, made), nested) in kinds.into_iter().flat_map(|k| made.map(|m| (k, m))).flat_map(|c| [(c, false), (c, true)]) {
        let case = format!("{kind}, {made}, nested {nested}");
        let mut d = Document::new(100.0, 50.0);
        d.swatches.extend([spot("Gold", gold), spot("Mint", mint)]);
        let strips = [("Gold", gold, 0.0), ("Mint", mint, 50.0)].map(|(name, color, x)| {
            let paint = Paint::Solid { color, swatch: Some(name.into()), tint: 1.0 };
            let look = Appearance::basic(paint, Paint::None, 0.0);
            Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), look))
        });
        let art = Node::group(d.alloc_id(), strips.to_vec());
        let mut src = dir.file(&format!("{kind}.vectorcraft"));
        write_with_effect(&src, d, art, kind);
        if nested {
            let mut outer = session();
            place(&mut outer, &src);
            src = dir.file(&format!("outer-{kind}.vectorcraft"));
            write(&src, &vectorcraft_format::save_file(&outer.doc().unwrap().doc));
        }
        let mut s = session();
        // The document has a Mint of its own, of another color.
        let own = spot("Mint", Color::rgb8(0, 80, 0));
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.push(own.clone());
        let mut id = place(&mut s, &src).0;
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        // The live object or group around the placed document, if any.
        let around = match made {
            "group effect" => Some(("object.group", json!({}))),
            "envelope" => Some(("object.envelope.makeWithWarp", json!({"style": "arch", "bend": 0}))),
            "repeat" => Some(("object.repeat.grid", json!({"rows": 1, "cols": 2}))),
            _ => None,
        };
        if let Some((command, params)) = around {
            id = s.execute(command, &params).unwrap()["id"].as_u64().unwrap();
        }
        if made.ends_with("effect") {
            s.execute("effect.apply", &json!({"ids": [id], "item": null, "effect": "distort.transform", "params": {"moveH": 10}})).unwrap();
        }
        let over = see_through_rect(&mut s, 240.0);
        let before = picture(&s);
        s.execute("object.flattenTransparency", &json!({"ids": [id, over], "balance": 100})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(!doc.has_placed(), "{case}");
        let mut links = std::collections::BTreeSet::new();
        doc.walk(|n| {
            for i in &n.appearance.items {
                if let Paint::Solid { swatch: Some(name), .. } = i.paint() {
                    links.insert(name.clone());
                }
            }
        });
        assert_eq!(links.into_iter().collect::<Vec<_>>(), ["Gold"], "{case}: the Mint strip keeps its color, unlinked");
        assert_eq!(doc.swatch("Gold"), Some(&spot("Gold", gold)), "{case}: the swatch joins the document");
        assert_eq!(doc.swatch("Mint"), Some(&own), "{case}");
        // The strips meet at x 200, or at x 210 where the effect moves them. The rectangle starts at x 240.
        let after = picture(&s);
        // The canvas draws Repeat copies and reshaped non-nested paths correctly.
        let reference_case = kind == "path" && !nested;
        let expected = if made == "repeat" || reference_case { &before } else { &flattened[made] };
        assert!(changed(expected, &after) < 0.005, "{case}");
        let strips = (picture_at(&after, 180, 150), picture_at(&after, 225, 150));
        assert!(near(strips.0, [200, 160, 30]) && near(strips.1, [60, 200, 150]), "{case}: {strips:?}");
        if reference_case {
            flattened.insert(made, after);
        }
    }
}

/// Art that a geometry effect or an envelope makes of a placed document takes the brushes of its
/// file, also when the document has another brush of that name or none, in paths, symbols and
/// pattern tiles. The colors of the brush link to swatches as the file's other art does.
#[test]
fn flattening_a_reshaped_placed_document_paints_its_strokes_with_the_brushes_of_its_file() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-flatten-reshaped-brushes");
    let spot = |name: &str, c: Color| vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(c), global: true, spot: true };
    let (gold, mint) = (Color::rgb8(200, 160, 30), Color::rgb8(60, 200, 150));
    let band = |art: Node| vectorcraft_brush::Brush {
        name: "Band".into(),
        kind: vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush {
            art,
            colorization: vectorcraft_brush::Colorization::None,
            ..Default::default()
        }),
    };
    let kinds = ["path", "symbol", "tile"];
    let made = ["own effect", "group effect", "envelope"];
    // Whether the file is placed in another placed file, and whether the document has a "Band" too.
    let places = [(false, true), (true, true), (true, false)];
    for ((kind, made), (nested, same_name)) in kinds.into_iter().flat_map(|k| made.map(|m| (k, m))).flat_map(|c| places.map(|p| (c, p))) {
        let case = format!("{kind}, {made}, nested {nested}, brush of that name {same_name}");
        let mut d = Document::new(100.0, 50.0);
        d.swatches.extend([spot("Gold", gold), spot("Mint", mint)]);
        // The brush is 40 pt across: gold along the first half of a stroke and mint along the other.
        let halves = [("Gold", gold, 0.0), ("Mint", mint, 50.0)].map(|(name, color, x)| {
            let paint = Paint::Solid { color, swatch: Some(name.into()), tint: 1.0 };
            let look = Appearance::basic(paint, Paint::None, 0.0);
            Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 40.0)), look))
        });
        let art = Node::group(d.alloc_id(), halves.to_vec());
        vectorcraft_brush::store(&mut d, &[band(art)]);
        let mut look_brushed = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look_brushed.stroke_mut().unwrap().brush = Some("Band".into());
        let mut art = Node::path(d.alloc_id(), shapes::line((0.0, 25.0).into(), (100.0, 25.0).into()), look_brushed);
        if kind == "tile" {
            let mut pattern = vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(art)]);
            pattern.tile = Rect::new(0.0, 0.0, 100.0, 50.0);
            d.patterns.push(pattern);
            let paint = Paint::Pattern { pattern: "Tile".into(), xf: Default::default() };
            let look = Appearance::basic(paint, Paint::None, 0.0);
            art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look);
        }
        let mut src = dir.file(&format!("{kind}.vectorcraft"));
        write_with_effect(&src, d, art, if kind == "symbol" { kind } else { "path" });
        if nested {
            let mut outer = session();
            place(&mut outer, &src);
            src = dir.file(&format!("outer-{kind}.vectorcraft"));
            write(&src, &vectorcraft_format::save_file(&outer.doc().unwrap().doc));
        }
        let mut s = session();
        // The document has a Mint of its own, of another color, and may have a red brush named as the
        // file's.
        let own = spot("Mint", Color::rgb8(0, 80, 0));
        let host = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        host.swatches.push(own.clone());
        if same_name {
            let art = Node::path(host.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 40.0)), look(RED));
            vectorcraft_brush::store(host, &[band(art)]);
        }
        let mut id = place(&mut s, &src).0;
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        // The live object or group around the placed document, if any.
        let around = match made {
            "group effect" => Some(("object.group", json!({}))),
            "envelope" => Some(("object.envelope.makeWithWarp", json!({"style": "arch", "bend": 0}))),
            _ => None,
        };
        if let Some((command, params)) = around {
            id = s.execute(command, &params).unwrap()["id"].as_u64().unwrap();
        }
        if made.ends_with("effect") {
            s.execute("effect.apply", &json!({"ids": [id], "item": null, "effect": "distort.transform", "params": {"moveH": 10}})).unwrap();
        }
        let over = see_through_rect(&mut s, 240.0);
        s.execute("object.flattenTransparency", &json!({"ids": [id, over], "balance": 100})).unwrap();
        // The colors meet at x 200, or at x 210 where the effect moves them, and reach from y 130
        // to 170. The points are clear of the 1 pt line that a stroke without its brush draws.
        let after = picture(&s);
        let halves = (picture_at(&after, 180, 140), picture_at(&after, 225, 140));
        assert!(near(halves.0, [200, 160, 30]) && near(halves.1, [60, 200, 150]), "{case}: {halves:?}");
        let doc = &s.doc().unwrap().doc;
        assert!(!doc.has_placed(), "{case}");
        assert_eq!(doc.swatch("Mint"), Some(&own), "{case}");
        let mut links = std::collections::BTreeSet::new();
        doc.walk(|n| {
            for i in &n.appearance.items {
                if let Paint::Solid { swatch: Some(name), .. } = i.paint() {
                    links.insert(name.clone());
                }
            }
        });
        // Pattern fills can become part of an image, which has no links.
        if kind != "tile" {
            assert_eq!(links.into_iter().collect::<Vec<_>>(), ["Gold"], "{case}: the mint half keeps its color, unlinked");
            assert_eq!(doc.swatch("Gold"), Some(&spot("Gold", gold)), "{case}: the swatch joins the document");
        }
    }
}

#[test]
fn transparency_inside_a_placed_document_flattens_in_files_without_transparency() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-flatten-inside");
    let src = dir.file("pale.vectorcraft");
    strips_source(&src, &[], &[Paint::solid(Color::rgb8(255, 0, 0))], 0.5);
    let mut s = session();
    let id = place(&mut s, &src);
    let note =
        |v: &Value| v["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().is_some_and(|w| w.contains("transparency is flattened"))));
    let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false})).unwrap();
    assert!(note(&v), "{:?}", v["warnings"]);
    let (page, _) = cmd::fileio::page_document(&decode(&v), 0, &Default::default()).unwrap();
    assert!(!page.layers.iter().any(|l| l.shows_transparency()));
    assert_eq!(pdf_contents(&decode(&v)).0, 0, "vectors");
    let pixel = vectorcraft_render::Renderer::new().render_region(&page, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixel(200, 150);
    assert!(near([pixel[0], pixel[1], pixel[2]], [255, 127, 127]), "{pixel:?}");
    let v = s.execute("document.exportEps", &json!({"previewFormat": "none", "thumbnails": false})).unwrap();
    assert!(note(&v), "{:?}", v["warnings"]);
    // Flatten Transparency flattens the object alone.
    let before = picture(&s);
    let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
    assert_eq!((r["rasterized"].as_u64(), r["vector"].as_u64()), (Some(0), Some(1)), "{r}");
    assert!(changed(&before, &picture(&s)) < 0.005);
    // Without transparency the object stays linked.
    let src = dir.file("solid.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
    assert_eq!((r["ids"].as_array().map(Vec::len), counts(&s.doc().unwrap().doc).2), (Some(1), 1), "{r}");
}

/// The image of a faint gradient inside a placed document keeps the gradient's look, also without
/// antialiasing (the High preset).
#[test]
fn a_faint_gradient_inside_a_placed_document_stays_in_its_image() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-flatten-faint");
    for stops in [false, true] {
        let src = dir.file(&format!("faint-{stops}.vectorcraft"));
        let mut gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient {
            kind: vectorcraft_color::GradientKind::Diamond,
            ..Default::default()
        });
        if stops {
            for stop in &mut gradient.gradient.stops {
                stop.opacity = 0.25;
            }
        }
        strips_source(&src, &[], &[Paint::Gradient(Box::new(gradient))], if stops { 1.0 } else { 0.25 });
        let mut s = session();
        let id = place(&mut s, &src);
        let before = picture(&s);
        let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0], "preset": "high", "lineArtPpi": 144, "gradientPpi": 144})).unwrap();
        assert_eq!(r["rasterized"], 1, "{r}");
        assert!(changed(&before, &picture(&s)) < 0.005, "stop opacity {stops}");
    }
}

/// A placed document whose transparency is in the art of one of its symbols.
#[test]
fn transparency_in_a_placed_documents_symbol_flattens_in_files_without_transparency() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-flatten-symbol");
    let src = dir.file("badge.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    let layer = d.layers[0].id;
    let mut art = Node::path(vectorcraft_doc::NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(BLUE));
    art.opacity = 0.5;
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Pale".into(), art: std::sync::Arc::new(art) });
    let id = d.alloc_id();
    d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Pale".into(), xf: craft_geom::Affine::IDENTITY })).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    let mut s = session();
    place(&mut s, &src);
    let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false})).unwrap();
    let (page, _) = cmd::fileio::page_document(&decode(&v), 0, &Default::default()).unwrap();
    assert!(!page.layers.iter().any(|l| l.shows_transparency()));
    assert_eq!(pdf_contents(&decode(&v)).0, 0, "vectors");
    let pixel = vectorcraft_render::Renderer::new().render_region(&page, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixel(200, 150);
    assert!(pixel[2] > pixel[0] && pixel[2] > pixel[1], "the translucent symbol remains blue: {pixel:?}");
}

/// A placed document's image with see-through pixels leaves no transparency in a PDF/X-3 file.
#[test]
fn a_see_through_image_inside_a_placed_document_flattens_for_pdfx() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-flatten-image");
    let (png, card) = (dir.file("pale.png"), dir.file("card.vectorcraft"));
    let raw: Vec<u8> = [200, 30, 30, 128].repeat(16);
    let img = craft_image_codecs::Image::from_raw(4, 4, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, raw).unwrap();
    write(&png, &craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &Default::default()).unwrap());
    let mut s = session();
    s.execute("file.place", &json!({"path": png, "link": false, "at": [200, 150]})).unwrap();
    save(&mut s, &card);
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    place(&mut s, &card);
    for (standard, masked) in [("pdfX4", true), ("pdfX3", false)] {
        let v = s.execute("document.exportPdf", &json!({"standard": standard})).unwrap();
        let text = String::from_utf8_lossy(&decode(&v)).into_owned();
        assert_eq!(text.contains("/SMask"), masked, "{standard}");
        let (page, _) = cmd::fileio::page_document(&decode(&v), 0, &Default::default()).unwrap();
        let pixel = vectorcraft_render::Renderer::new().render_region(&page, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixel(200, 150);
        assert!(pixel[0] > pixel[1] && pixel[0] > pixel[2], "the exported image remains red: {standard}, {pixel:?}");
    }
}

/// A placed document's own symbols, and a placed document inside it, count as its art.
#[test]
fn flattening_reaches_the_symbols_and_placed_documents_inside_a_placed_document() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("placed-flatten-nested");
    let (badge, card) = (dir.file("badge.vectorcraft"), dir.file("card.vectorcraft"));
    star_source(&badge, "flattened star");
    let mut s = session();
    place(&mut s, &badge);
    save(&mut s, &card);
    let mut s = session();
    parent_star(&mut s);
    let r = s.execute("file.place", &json!({"path": card, "at": [200, 150]})).unwrap();
    let id = r["ids"][0].as_u64().unwrap();
    let over = see_through_rect(&mut s, 200.0);
    let before = picture(&s);
    let r = s.execute("object.flattenTransparency", &json!({"ids": [id, over]})).unwrap();
    assert_eq!(r["rasterized"], 0, "{r}");
    assert_eq!((counts(&s.doc().unwrap().doc).0, counts(&s.doc().unwrap().doc).2), (0, 0));
    assert!(changed(&before, &picture(&s)) < 0.005);
}

#[test]
fn flattening_regression_pattern_regions_keep_only_matching_swatch_links() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-pattern-swatches");
    let src = dir.file("tile.vectorcraft");
    let red = Color::rgb8(255, 0, 0);
    let swatch = |color| vectorcraft_color::Swatch { name: "Tile ink".into(), paint: Paint::solid(color), global: true, spot: true };
    let mut d = Document::new(100.0, 50.0);
    d.swatches.push(swatch(red));
    d.images.insert("pic".into(), flatten_image(255));
    let ink = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)),
        Appearance::basic(Paint::Solid { color: red, swatch: Some("Tile ink".into()), tint: 1.0 }, Paint::None, 0.0),
    );
    let mut image = flatten_image_node(d.alloc_id(), Rect::new(50.0, 0.0, 100.0, 50.0));
    image.opacity = 0.5;
    d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(ink), Arc::new(image)]));
    let n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)),
        Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0),
    );
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    for (own, linked) in [(Some(red), true), (Some(Color::rgb8(0, 0, 255)), false), (None, true)] {
        let mut s = session();
        if let Some(color) = own {
            Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.push(swatch(color));
        }
        let id = place(&mut s, &src);
        let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
        assert!(r["vector"].as_u64().unwrap() > 0, "{r}");
        let doc = &s.doc().unwrap().doc;
        let mut links = Vec::new();
        doc.walk(|n| {
            for i in &n.appearance.items {
                if let Paint::Solid { swatch: Some(name), .. } = i.paint() {
                    links.push(name.clone());
                }
            }
        });
        assert_eq!(!links.is_empty(), linked, "{own:?}: {links:?}");
        assert_eq!(doc.swatch("Tile ink"), Some(&swatch(own.unwrap_or(red))));
    }
}

#[test]
fn flattening_regression_grouped_spot_definitions_join_only_when_missing() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-grouped-swatches");
    let src = dir.file("group.vectorcraft");
    let red = Color::rgb8(255, 0, 0);
    let ink = vectorcraft_color::Swatch { name: "Grouped ink".into(), paint: Paint::solid(red), global: true, spot: true };
    let mut d = Document::new(100.0, 50.0);
    d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Inks".into(), swatches: vec![ink.clone()] });
    let n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)),
        Appearance::basic(Paint::Solid { color: red, swatch: Some(ink.name.clone()), tint: 1.0 }, Paint::None, 0.0),
    );
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    for own in [None, Some(ink.clone()), Some(vectorcraft_color::Swatch { paint: Paint::solid(Color::rgb8(0, 0, 255)), ..ink.clone() })] {
        let mut s = session();
        if let Some(w) = &own {
            Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.push(w.clone());
        }
        let id = place(&mut s, &src);
        let over = see_through_rect(&mut s, 200.0);
        s.execute("object.flattenTransparency", &json!({"ids": [id.0, over]})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.swatch(&ink.name), Some(own.as_ref().unwrap_or(&ink)));
        assert_eq!(doc.swatches_iter().filter(|w| w.name == ink.name).count(), 1);
        let pdf = s.execute("document.exportPdf", &json!({"preserveEditing": false})).unwrap();
        let text = String::from_utf8_lossy(&decode(&pdf)).into_owned();
        assert_eq!(text.contains("/Separation"), own.as_ref().is_none_or(|w| w == &ink), "the surviving link exports as a spot ink");
    }
}

#[test]
fn flattening_regression_coverage_expands_decorated_placements() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-decorated-coverage");
    let src = dir.file("source.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 10.0, 80.0, 40.0)), look(RED));
    art.opacity = 0.25;
    d.insert(Some(d.layers[0].id), 0, art).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    for (nested, fill) in [(false, false), (false, true), (true, false), (true, true)] {
        for unused in [false, true] {
            let mut s = session();
            let mut id = place(&mut s, &src);
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let n = doc.node_mut(id).unwrap();
            n.appearance =
                Appearance::basic(if fill { Paint::solid(Color::rgb8(0, 255, 0)) } else { Paint::None }, Paint::solid(Color::rgb8(0, 0, 255)), 8.0)
                    .into();
            for item in &mut n.appearance.items {
                match item {
                    vectorcraft_doc::AppearanceItem::Fill(f) => f.opacity = 0.25,
                    vectorcraft_doc::AppearanceItem::Stroke(s) => s.opacity = 0.25,
                }
            }
            if nested {
                let outer = dir.file(&format!("outer-{fill}.vectorcraft"));
                write(&outer, &vectorcraft_format::save_file(&s.doc().unwrap().doc));
                s = session();
                id = place(&mut s, &outer);
            }
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
            s.execute("transparency.set", &json!({"ids": [group], "opacity": 80})).unwrap();
            if unused {
                // A pattern whose tile draws a transparent Bitmap, used by nothing that is flattened.
                let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                let mut tile = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look(RED));
                tile.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "rasterize".into(),
                    params: json!({"colorModel": "bitmap", "background": "transparent"}),
                    visible: true,
                });
                doc.patterns.push(vectorcraft_doc::PatternDef::new("Unused Bitmap", vec![Arc::new(tile)]));
            }
            let region = Rect::new(0.0, 0.0, 400.0, 300.0);
            let before = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, true);
            let result = s
                .execute(
                    "object.flattenTransparency",
                    &json!({
                        "ids": [group], "balance": 0, "preserveAlpha": false, "antiAlias": false,
                        "clipComplexRegions": false, "lineArtPpi": 72, "gradientPpi": 72
                    }),
                )
                .unwrap();
            assert!(result["rasterized"].as_u64().unwrap() > 0, "{result}");
            let after = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, false);
            let shown = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, true);
            assert!(!before.pixels.is_empty(), "the comparison must cover rendered pixels");
            assert_eq!(before.pixels.len(), shown.pixels.len(), "the entire image must be compared");
            assert!(
                before.pixels.iter().zip(&shown.pixels).all(|(a, b)| a.abs_diff(*b) <= 2),
                "nested {nested}, fill {fill}: the entire flattened picture must match the original over white"
            );
            let (want, got) = (before.pixel(200, 150), after.pixel(200, 150));
            assert_eq!(got[3], 255, "nested {nested}, fill {fill}, unused pattern {unused}: painted interiors stay opaque");
            for (a, b) in want.into_iter().zip(got) {
                assert!(a.abs_diff(b) <= 2, "nested {nested}, fill {fill}: {want:?} != {got:?}");
            }
            // The fill and the stroke of the placed document are not drawn, so they cover nothing.
            for (x, y) in [(149, 150), (160, 135), (100, 100)] {
                assert_eq!(after.pixel(x, y)[3], 0, "nested {nested}, fill {fill}, unused pattern {unused}, ({x}, {y}): empty space stays empty");
            }
        }
    }
}

#[test]
fn flattening_regression_coverage_leaves_hidden_resource_art_hidden() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for shown in [false, true] {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(190.0, 120.0, 210.0, 180.0)), look(RED));
        art.opacity = 0.25;
        d.symbols.push(vectorcraft_doc::Symbol { name: "Coverage".into(), art: Arc::new(art), dynamic: false });
        let mut symbol = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Coverage".into(), xf: Default::default() });
        symbol.visible = shown;
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient {
            kind: vectorcraft_color::GradientKind::Diamond,
            ..Default::default()
        })));
        let sides: Vec<_> = [150.0, 220.0]
            .into_iter()
            .map(|x| {
                Arc::new(Node::path(
                    d.alloc_id(),
                    shapes::rectangle(Rect::new(x, 120.0, x + 30.0, 180.0)),
                    Appearance::basic(gradient.clone(), Paint::None, 0.0),
                ))
            })
            .collect();
        let id = d.alloc_id();
        let mut group = Node::new(id, NodeKind::Group { children: vec![sides[0].clone(), Arc::new(symbol), sides[1].clone()], clip: false });
        group.opacity = 0.5;
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        let result =
            s.execute("object.flattenTransparency", &json!({"ids": [id.0], "antiAlias": false, "lineArtPpi": 72, "gradientPpi": 72})).unwrap();
        assert!(result["rasterized"].as_u64().unwrap() > 0, "{result}");
        let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, false);
        assert_eq!(img.pixel(200, 150)[3] > 0, shown, "hidden symbol coverage must not fill the gap");
        assert!(img.pixel(160, 150)[3] > 0 && img.pixel(230, 150)[3] > 0, "visible gradients remain");
    }
}

#[test]
fn flattening_regression_coverage_outlines_type_in_each_placed_files_fonts() {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    use vectorcraft_doc::{CompositeFont, CompositePart, CompositeParts};
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-coverage-fonts");
    let definition = |baseline| {
        let mut part = CompositePart::new(vectorcraft_text::FALLBACK_FAMILY, "Regular");
        part.baseline = baseline;
        CompositeFont { name: "Coverage font".into(), parts: CompositeParts::all(part), custom: Vec::new() }
    };
    for defined in [false, true] {
        let src = dir.file(&format!("type-{defined}.vectorcraft"));
        let mut d = Document::new(100.0, 80.0);
        if defined {
            d.composite_fonts.push(definition(40.0));
        }
        let style = CharStyle { font_family: "Coverage font".into(), size: 36.0, fill: Paint::solid(Color::rgb8(200, 0, 0)), ..Default::default() };
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 60.0), "HH", style))));
        n.opacity = 0.5;
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
        for nested in [false, true] {
            let wrapper = dir.file(&format!("wrapper-{defined}.vectorcraft"));
            if nested {
                let mut outer = session();
                Arc::make_mut(&mut outer.doc_mut().unwrap().doc).composite_fonts.push(definition(-20.0));
                place(&mut outer, &src);
                save(&mut outer, &wrapper);
            }
            let src = if nested { &wrapper } else { &src };
            for host in [false, true] {
                let mut s = session();
                if host {
                    Arc::make_mut(&mut s.doc_mut().unwrap().doc).composite_fonts.push(definition(-40.0));
                }
                let id = place(&mut s, src);
                let render = |s: &Session| {
                    vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(140.0, 100.0, 260.0, 200.0), 1.0, false)
                };
                let before = render(&s);
                assert!(before.pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0), "the fixture draws type");
                let result = s
                    .execute(
                        "object.flattenTransparency",
                        &json!({"ids": [id.0], "balance": 0, "antiAlias": false, "preserveAlpha": true, "lineArtPpi": 72}),
                    )
                    .unwrap();
                assert!(result["rasterized"].as_u64().unwrap() > 0, "{result}");
                let after = render(&s);
                let lost =
                    before.pixels.as_chunks::<4>().0.iter().zip(after.pixels.as_chunks::<4>().0).filter(|(a, b)| a[3] > 100 && b[3] == 0).count();
                assert_eq!(lost, 0, "defined {defined}, host {host}, nested {nested}: real glyph interiors must survive coverage");
            }
        }
    }
}

#[test]
fn flattening_regression_print_warnings_follow_the_selected_layers() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-print-layers");
    let src = dir.file("pale.vectorcraft");
    strips_source(&src, &[], &[Paint::solid(Color::rgb8(255, 0, 0))], 0.5);
    let mut s = session();
    place(&mut s, &src);
    let layer = s.doc().unwrap().doc.layers[0].id;
    for (visible, printable, which, warns) in [
        (true, false, "visiblePrintable", false),
        (true, false, "visible", true),
        (false, true, "visible", false),
        (false, true, "all", true),
        (true, true, "visiblePrintable", true),
    ] {
        s.execute("layer.setProps", &json!({"id": layer.0, "visible": visible, "printable": printable})).unwrap();
        let r = s.execute("file.print", &json!({"format": "postscript", "settings": {"printLayers": which}})).unwrap();
        let has_note = r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("transparency is flattened"));
        assert_eq!(has_note, warns, "visible {visible}, printable {printable}, {which}: {}", r["warnings"]);
    }
}

#[test]
fn flattening_regression_brush_regions_unlink_conflicting_swatches() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-brush-swatches");
    let src = dir.file("stroke.vectorcraft");
    let red = Color::rgb8(255, 0, 0);
    let ink = vectorcraft_color::Swatch { name: "Brush ink".into(), paint: Paint::solid(red), global: true, spot: true };
    let mut d = Document::new(100.0, 50.0);
    d.swatches.push(ink.clone());
    let art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 20.0)),
        Appearance::basic(Paint::Solid { color: red, swatch: Some(ink.name.clone()), tint: 1.0 }, Paint::None, 0.0),
    );
    let brush = vectorcraft_brush::Brush {
        name: "Ink stroke".into(),
        kind: vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush {
            art,
            colorization: vectorcraft_brush::Colorization::None,
            ..Default::default()
        }),
    };
    vectorcraft_brush::store(&mut d, &[brush]);
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(red), 20.0);
    appearance.stroke_mut().unwrap().brush = Some("Ink stroke".into());
    let n = Node::path(d.alloc_id(), shapes::line(craft_geom::Point::new(0.0, 25.0), craft_geom::Point::new(100.0, 25.0)), appearance);
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    for agrees in [false, true] {
        let mut s = session();
        let own = if agrees { ink.clone() } else { vectorcraft_color::Swatch { paint: Paint::solid(Color::rgb8(0, 0, 255)), ..ink.clone() } };
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.push(own.clone());
        let id = place(&mut s, &src);
        let over = see_through_rect(&mut s, 220.0);
        s.execute("object.flattenTransparency", &json!({"ids": [id.0, over]})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let mut linked = false;
        doc.walk(|n| {
            linked |= n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Solid { swatch: Some(name), .. } if name == "Brush ink"))
        });
        assert_eq!(linked, agrees);
        assert_eq!(doc.swatch(&ink.name), Some(&own));
    }
}

#[test]
fn flattening_regression_nested_swatches_use_their_own_definitions() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-nested-swatches");
    let inner = dir.file("inner.vectorcraft");
    let outer = dir.file("outer.vectorcraft");
    let red = Color::rgb8(255, 0, 0);
    let ink = vectorcraft_color::Swatch { name: "Shared name".into(), paint: Paint::solid(red), global: true, spot: true };
    let mut d = Document::new(100.0, 50.0);
    d.swatches.push(ink.clone());
    let art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)),
        Appearance::basic(Paint::Solid { color: red, swatch: Some(ink.name.clone()), tint: 1.0 }, Paint::None, 0.0),
    );
    d.symbols.push(vectorcraft_doc::Symbol { name: "Inner ink".into(), art: Arc::new(art), dynamic: false });
    let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner ink".into(), xf: Default::default() });
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    write(&inner, &vectorcraft_format::save_file(&d));
    for parent_defines in [false, true] {
        for host in [None, Some(red), Some(Color::BLACK)] {
            let mut src = session();
            place(&mut src, &inner);
            if parent_defines {
                Arc::make_mut(&mut src.doc_mut().unwrap().doc)
                    .swatches
                    .push(vectorcraft_color::Swatch { paint: Paint::solid(Color::rgb8(0, 0, 255)), ..ink.clone() });
            }
            save(&mut src, &outer);
            let mut s = session();
            if let Some(color) = host {
                Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.push(vectorcraft_color::Swatch { paint: Paint::solid(color), ..ink.clone() });
            }
            let id = place(&mut s, &outer);
            let prefix = format!("{}{}/", vectorcraft_doc::placed_document::RESOURCE_PREFIX, placed(&s, id).key);
            let mounted = s.doc().unwrap().doc.with_placed_art().into_owned();
            let inner_symbol = mounted.symbols.iter().find(|symbol| symbol.name.ends_with("/Inner ink")).unwrap();
            assert!(!inner_symbol.name.starts_with(&prefix), "nested symbol namespaces do not match their parent's prefix");
            let over = see_through_rect(&mut s, 240.0);
            s.execute("object.flattenTransparency", &json!({"ids": [id.0, over]})).unwrap();
            let mut linked = false;
            s.doc().unwrap().doc.walk(|n| {
                linked |= n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Solid { swatch: Some(name), .. } if name == "Shared name"))
            });
            assert_eq!(linked, host.is_none_or(|color| color == red), "inner symbol uses its own ink: parent {parent_defines}, host {host:?}");
            let expected = vectorcraft_color::Swatch { paint: Paint::solid(host.unwrap_or(red)), ..ink.clone() };
            assert_eq!(s.doc().unwrap().doc.swatch(&ink.name), Some(&expected));
        }
    }
}

#[test]
fn flattening_regression_documented_raster_and_placement_limits() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-documented-limits");
    let src = dir.file("solid.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    for own_fill in [false, true] {
        for balance in [0, 100] {
            let mut s = session();
            let id = place(&mut s, &src);
            if own_fill {
                s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#00ff00"})).unwrap();
            }
            let over = see_through_rect(&mut s, 200.0);
            let r = s
                .execute(
                    "object.flattenTransparency",
                    &json!({"ids": [id.0, over], "balance": balance, "clipComplexRegions": false, "lineArtPpi": 72}),
                )
                .unwrap();
            // A placed document draws only its file's art, so a fill of its own needs no image.
            assert_eq!(r["rasterized"].as_u64().unwrap() > 0, balance == 0, "own fill {own_fill}: {r}");
            if balance == 0 {
                assert_eq!(r["vector"], 0, "balance zero rasterizes solid paths too");
            } else {
                assert!(r["vector"].as_u64().unwrap() > 0, "{r}");
            }
            assert_eq!(counts(&s.doc().unwrap().doc).2, 0);
        }
    }
}

#[test]
fn saving_a_document_refreshes_the_open_documents_that_place_it() {
    let dir = Folder::new("placed-refresh");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    let parent = s.active_index().unwrap();
    // Open the file, recolour it and save it.
    s.execute("document.open", &json!({"path": src})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#1414e6"})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    let child = s.active_index().unwrap();
    assert_ne!(parent, child);
    let doc = &s.documents()[parent];
    assert_eq!(doc.history.undo.last().unwrap().label, "Update Links");
    assert!(near(centre_colour(&doc.doc), BLUE), "shows the saved version");
    assert!(matches!(doc.doc.node(id).map(|n| &n.kind), Some(NodeKind::PlacedDocument(_))));
    assert_eq!(s.active_index(), Some(child), "the saved document stays active");
}

/// A save that also writes a file for each artboard refreshes the open documents that place one of those files, with
/// their placements of the document itself in the same step. A placement of an artboard file that a save leaves as it
/// is stays as it is.
#[test]
fn saving_a_file_for_each_artboard_refreshes_the_open_documents_that_place_one() {
    let dir = Folder::new("placed-refresh-artboards");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    s.execute("document.open", &json!({"path": src})).unwrap();
    s.execute("artboard.new", &json!({"x": 200, "y": 0, "width": 50, "height": 50})).unwrap();
    let child = s.active_index().unwrap();
    let files = s.execute("document.save", &json!({"separateArtboards": true})).unwrap()["files"].clone();
    assert_eq!(files.as_array().map(Vec::len), Some(3), "the document and its two artboards: {files}");
    let board = files[1].as_str().expect("the first artboard's file").to_string();
    let parents = [vec![&board], vec![&board, &src]].map(|placed| {
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        for file in placed {
            place(&mut s, file);
        }
        s.active_index().unwrap()
    });
    let shown = |s: &Session, parent: usize| {
        let mut shown = vec![];
        s.documents()[parent].doc.visit_placed(|_, p| shown.push((p.link.path.clone(), p.link.hash.clone())));
        // The artboard's file is the first by name.
        shown.sort();
        shown
    };
    let now = |file: &String| (file.clone(), Some(vectorcraft_doc::links::hash_bytes(&std::fs::read(file).unwrap())));
    for (color, both) in [("#1414e6", true), ("#14e614", false)] {
        s.execute("document.activate", &json!({"index": child})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
        s.execute("paint.setFill", &json!({"color": color})).unwrap();
        let steps = parents.map(|parent| s.documents()[parent].history.undo.len());
        let before = now(&board);
        s.execute("document.save", &json!({"separateArtboards": both})).unwrap();
        assert_eq!(now(&board) != before, both, "{color}: the save writes the artboard's file");
        assert_eq!(shown(&s, parents[0]), [now(&board)], "{color}");
        assert_eq!(shown(&s, parents[1]), [now(&board), now(&src)], "{color}");
        let made = [0, 1].map(|i| s.documents()[parents[i]].history.undo.len() - steps[i]);
        assert_eq!(made, [usize::from(both), 1], "{color}: one step for a document that shows a new version");
        let label = s.documents()[parents[1]].history.undo.last().map(|step| step.label.clone());
        assert_eq!(label.as_deref(), Some("Update Links"), "{color}");
    }
}

/// An artboard file saved through a symbolic link refreshes a placement through its real path.
#[cfg(unix)]
#[test]
fn saving_artboards_through_a_symlink_refreshes_placements_at_the_real_path() {
    let dir = Folder::new("placed-refresh-artboards-symlink");
    std::fs::create_dir(dir.file("real")).unwrap();
    std::os::unix::fs::symlink(dir.file("real"), dir.file("alias")).unwrap();
    let src = dir.file("alias/logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);

    let mut s = session();
    open(&mut s, &src);
    s.execute("artboard.new", &json!({"x": 200, "y": 0, "width": 50, "height": 50})).unwrap();
    let child = s.active_index().unwrap();
    let options = json!({"path": src, "separateArtboards": true, "preview": false, "pdfCompatible": false});
    let first = s.execute("document.save", &options).unwrap();
    let board = std::fs::canonicalize(first["files"][1].as_str().expect("the first artboard's file")).unwrap();
    let hash = || vectorcraft_doc::links::hash_bytes(&std::fs::read(&board).unwrap());
    let before = hash();

    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = place(&mut s, board.to_str().unwrap());
    let parent = s.active_index().unwrap();
    assert_eq!(placed(&s, id).link.hash.as_deref(), Some(before.as_str()));
    s.execute("document.activate", &json!({"index": child})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#1414e6"})).unwrap();
    s.execute("document.save", &options).unwrap();

    let after = hash();
    assert_ne!(after, before);
    s.execute("document.activate", &json!({"index": parent})).unwrap();
    assert_eq!(placed(&s, id).link.hash.as_deref(), Some(after.as_str()));
}

/// A document that a client confined to one folder opened shows the new version of the artboard file in that folder. An
/// artboard file that is a link to a file outside the folder stays as it is there, and the save tells nothing about it.
#[cfg(unix)]
#[test]
fn a_save_refreshes_only_the_artboard_files_that_the_documents_opener_may_read() {
    let (dir, outside) = (Folder::new("placed-artboards-roots"), Folder::new("placed-artboards-outside"));
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    s.execute("document.open", &json!({"path": src})).unwrap();
    s.execute("artboard.new", &json!({"x": 200, "y": 0, "width": 50, "height": 50})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap();
    let child = s.active_index().unwrap();
    let files = s.execute("document.save", &json!({"separateArtboards": true})).unwrap()["files"].clone();
    let [readable, linked] = [1_usize, 2].map(|i| files[i].as_str().expect("an artboard's file").to_string());
    std::fs::rename(&linked, outside.file("second.vectorcraft")).unwrap();
    std::os::unix::fs::symlink(outside.file("second.vectorcraft"), &linked).unwrap();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    place(&mut s, &readable);
    place(&mut s, &linked);
    let parent = s.active_index().unwrap();
    s.active_mut().unwrap().opened_by = crate::file_access::AutomationRoots::new(&[&dir.0], &[]).unwrap();
    let hash = |file: &String| vectorcraft_doc::links::hash_bytes(&std::fs::read(file).unwrap());
    let before = [&readable, &linked].map(hash);

    s.execute("document.activate", &json!({"index": child})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#1414e6"})).unwrap();
    let saved = s.execute("document.save", &json!({"separateArtboards": true})).unwrap();
    assert_eq!(saved["warnings"], json!([]));
    let now = [&readable, &linked].map(hash);
    assert!(now[0] != before[0] && now[1] != before[1], "the save writes both files");
    let mut shown = vec![];
    s.documents()[parent].doc.visit_placed(|_, p| shown.push((p.link.path.clone(), p.link.hash.clone())));
    shown.sort();
    let [[new, _], [_, old]] = [now, before];
    assert_eq!(shown, [(readable, Some(new)), (linked, Some(old))]);
}

/// Placed documents inside a symbol and a pattern of another open document are read again when
/// their file is saved, as one in the layers is.
#[test]
fn saving_a_document_refreshes_its_placed_copies_inside_symbols_and_patterns() {
    let dir = Folder::new("placed-refresh-nested");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    s.execute("symbol.new", &json!({"name": "Logo", "ids": [id.0]})).unwrap();
    let id = place(&mut s, &src);
    s.execute("object.pattern.make", &json!({"ids": [id.0], "edit": false})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    let parent = s.active_index().unwrap();
    let mut in_layers = 0;
    s.doc().unwrap().doc.walk(|n| in_layers += usize::from(matches!(n.kind, NodeKind::PlacedDocument(_))));
    assert_eq!(in_layers, 0, "no placed document in the layers");
    s.execute("document.open", &json!({"path": src})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#1414e6"})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    let hash = Some(vectorcraft_doc::links::hash_bytes(&std::fs::read(&src).unwrap()));
    let doc = &s.documents()[parent];
    assert_eq!(doc.history.undo.last().unwrap().label, "Update Links");
    assert!(near(centre_colour(&doc.doc), BLUE), "the symbol's instance shows the saved version");
    let mut hashes = vec![];
    doc.doc.visit_placed(|_, p| hashes.push(p.link.hash.clone()));
    assert_eq!(hashes, [hash.clone(), hash], "the symbol's, then the pattern's");
}

/// Saving a document reads it again for its placed copy in the art of a stored brush of another
/// open document, the only place that document shows it.
#[test]
fn saving_a_document_refreshes_its_placed_copy_in_a_stored_brush() {
    let dir = Folder::new("placed-refresh-brush");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    s.execute("brush.new", &json!({"type": "scatter", "name": "Logos", "ids": [id.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    let parent = s.active_index().unwrap();
    s.execute("document.open", &json!({"path": src})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#1414e6"})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    let hash = Some(vectorcraft_doc::links::hash_bytes(&std::fs::read(&src).unwrap()));
    let doc = &s.documents()[parent];
    assert_eq!(doc.history.undo.last().unwrap().label, "Update Links");
    let brush = vectorcraft_brush::find(&doc.doc, "Logos").unwrap();
    let mut hashes = vec![];
    brush.art()[0].walk(&mut |n| {
        if let NodeKind::PlacedDocument(p) = &n.kind {
            hashes.push(p.link.hash.clone());
        }
    });
    assert_eq!(hashes, [hash]);
}

/// A placed document kept only in a stored brush's art, whose file is gone and of which the
/// document holds only the preview, is output as its preview where the brush draws, with the warning
/// that says so.
#[test]
fn a_placed_document_in_a_stored_brush_without_its_file_is_output_as_its_preview() {
    let dir = Folder::new("placed-brush-preview");
    let src = dir.file("logo.vectorcraft");
    // Content of its own: files read are cached by content, and this one is removed.
    source(&src, 100.0, 50.0, RED, 3);
    let mut s = session();
    let id = place(&mut s, &src);
    s.execute("brush.new", &json!({"type": "scatter", "name": "Logos", "ids": [id.0]})).unwrap();
    // The copy in the layers has the save keep only the preview.
    let doc_path = dir.file("poster.vectorcraft");
    save(&mut s, &doc_path);
    std::fs::remove_file(&src).unwrap();
    let r = open(&mut s, &doc_path);
    assert_eq!(r["missingLinks"].as_array().map(Vec::len), Some(1), "{r}");
    s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    const PREVIEW: &str = "1 placed document output as its preview";
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    assert!(!svg["warnings"].to_string().contains(PREVIEW), "nothing draws the brush: {svg}");
    let line = s.execute("path.create", &json!({"d": "M100 300 L500 300"})).unwrap()["id"].clone();
    s.execute("brush.apply", &json!({"ids": [line], "name": "Logos"})).unwrap();
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    assert!(svg["warnings"].to_string().contains(PREVIEW), "{svg}");
}

#[test]
fn link_info_gives_the_artboards_size_not_pixels() {
    let dir = Folder::new("placed-info");
    let src = dir.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    s.execute("object.scale", &json!({"sx": 200})).unwrap();
    let i = s.execute("links.info", &json!({"id": id.0})).unwrap();
    assert_eq!((i["pageWidth"].as_f64(), i["pageHeight"].as_f64(), i["document"].as_bool()), (Some(100.0), Some(50.0), Some(true)), "{i}");
    assert!(i.get("pixelWidth").is_none() && i.get("ppi").is_none(), "no pixels: {i}");
    assert_eq!(
        (i["status"].as_str(), i["fileName"].as_str(), i["scale"].clone()),
        (Some("ok"), Some("logo.vectorcraft"), json!([200.0, 200.0])),
        "{i}"
    );
}

/// A confined caller's Link Info of a placed document whose file is outside its read roots has no
/// `link`, `path` or `location`, and keeps the file's name.
#[test]
fn link_info_leaves_out_a_placed_documents_path_outside_the_read_roots() {
    let away = Folder::new("placed-lrr-away");
    let home = Folder::new("placed-lrr-home");
    let src = away.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let mut s = session();
    let id = place(&mut s, &src);
    let roots = crate::file_access::AutomationRoots::new(&[&home.0], &[]).unwrap().unwrap();
    let i = crate::file_access::confine(Some(&roots), || s.execute("links.info", &json!({"id": id.0}))).unwrap();
    assert!(!i.to_string().contains("placed-lrr-away"), "{i}");
    assert_eq!(
        (i["fileName"].as_str(), i["document"].as_bool(), i["status"].as_str()),
        (Some("logo.vectorcraft"), Some(true), Some("missing")),
        "{i}"
    );
    let l = crate::file_access::confine(Some(&roots), || s.execute("links.list", &json!({}))).unwrap();
    assert!(!l.to_string().contains("placed-lrr-away") && l["links"][0]["name"] == "logo.vectorcraft", "{l}");
    let i = s.execute("links.info", &json!({"id": id.0})).unwrap();
    assert_eq!((&i["link"], &i["path"]), (&json!(src), &json!(src)), "unconfined: {i}");
}

/// `document.inspect` and `document.json` for a confined caller: the document's file, a placed
/// document and a linked image outside the read roots are not named by path, and the document
/// keeps its links.
#[test]
fn document_replies_leave_out_paths_outside_the_read_roots() {
    let away = Folder::new("doc-lrr-away");
    let home = Folder::new("doc-lrr-home");
    let src = away.file("logo.vectorcraft");
    source(&src, 100.0, 50.0, RED, 0);
    let pic = away.file("photo.png");
    write(&pic, &crate::tests_links::png(60, 30, BLUE));
    let mut s = session();
    let id = place(&mut s, &src);
    let r = s.execute("file.place", &json!({"path": pic, "at": [50, 50]})).unwrap();
    assert_eq!(r["linked"], true, "{r}");
    s.execute("variable.define", &json!({"name": "Photo", "kind": "image"})).unwrap();
    s.execute("dataset.new", &json!({"name": "Row", "values": {"Photo": pic}})).unwrap();
    let image = r["ids"][0].as_u64().unwrap();
    // A linked JavaScript file outside the read roots, and one given as a URL.
    let script = away.file("menu.js");
    write(&script, b"void 0;");
    let url = "https://example.com/scripts/menu.js";
    for file in [script.as_str(), url] {
        s.execute("svgInteractivity.addFile", &json!({"file": file})).unwrap();
    }
    let poster = away.file("poster.vectorcraft");
    save(&mut s, &poster);
    // The folder Export for Screens wrote to, and a pattern of the linked image being edited: its
    // definition before editing is kept beside the tile art.
    let out = away.file("out");
    s.execute("document.exportForScreens", &json!({"folder": out, "formats": [{"format": "svg"}]})).unwrap();
    let pattern = s.execute("object.pattern.make", &json!({"ids": [image], "edit": false})).unwrap()["name"].clone();
    s.execute("object.pattern.edit", &json!({"name": pattern})).unwrap();
    assert!(s.doc().unwrap().doc.pattern_edit.as_ref().is_some_and(|e| e.original.is_some()));
    let ask = |s: &mut Session, root: &std::path::Path, cmd: &str| {
        let roots = crate::file_access::AutomationRoots::new(&[root], &[]).unwrap().unwrap();
        crate::file_access::confine(Some(&roots), || s.execute(cmd, &json!({}))).unwrap()
    };
    let inspect = ask(&mut s, &home.0, "document.inspect");
    assert!(!inspect.to_string().contains("doc-lrr-away"), "{inspect}");
    assert!(inspect["path"].is_null() && inspect["uid"].is_u64(), "{inspect}");
    let model = ask(&mut s, &home.0, "document.json").to_string();
    assert!(!model.contains("doc-lrr-away"), "{model}");
    for name in ["logo.vectorcraft", "photo.png"] {
        assert!(model.contains(&format!("\"path\":\"{name}\"")), "{name}: {model}");
    }
    assert!(model.contains("{\"image\":\"photo.png\"}"), "{model}");
    assert!(model.contains(&format!("\"svg_scripts\":[\"menu.js\",\"{url}\"]")), "{model}");
    // The document keeps its links, and a caller whose read roots hold the files sees every path.
    assert_eq!(placed(&s, id).link.path, src);
    assert_eq!(s.doc().unwrap().doc.svg_scripts, [script.as_str(), url]);
    for model in [ask(&mut s, &away.0, "document.json"), s.execute("document.json", &json!({})).unwrap()] {
        let model = model.to_string();
        for path in [&src, &pic, &out, &script] {
            assert!(model.contains(&json!(path).to_string()), "{path}: {model}");
        }
    }
    assert_eq!(ask(&mut s, &away.0, "document.inspect")["path"], json!(poster));
    assert_eq!(s.execute("document.inspect", &json!({})).unwrap()["path"], json!(poster));
}

/// `document.json` for a confined caller: a linked image in a brush's art outside the read roots
/// is named by its file name, a stored brush entry that does not read as a brush is left out, and a
/// link inside them whose stored relative path leads outside them loses that relative path.
#[test]
fn document_json_checks_brush_art_and_relative_paths_against_the_read_roots() {
    let away = Folder::new("doc-brr-away");
    let home = Folder::new("doc-brr-home");
    let pic = away.file("photo.png");
    write(&pic, &crate::tests_links::png(60, 30, BLUE));
    let near_pic = home.file("near.png");
    write(&near_pic, &crate::tests_links::png(20, 10, RED));
    let mut s = session();
    let r = s.execute("file.place", &json!({"path": pic, "at": [50, 50]})).unwrap();
    assert_eq!(r["linked"], true, "{r}");
    let image = r["ids"][0].as_u64().unwrap();
    let r = s.execute("file.place", &json!({"path": near_pic, "at": [150, 50]})).unwrap();
    assert_eq!(r["linked"], true, "{r}");
    s.execute("brush.new", &json!({"type": "art", "name": "Photo Band", "ids": [image]})).unwrap();
    save(&mut s, &home.file("poster.vectorcraft"));
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let lib = d.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(Value::as_array_mut).unwrap();
        lib.push(json!({"name": "Broken Band", "type": "unknown kind", "note": pic}));
        d.update_links(|l| {
            if l.name() == "near.png" {
                l.relative = Some("../doc-brr-away/near.png".into());
            }
        });
    }
    let unconfined = s.execute("document.json", &json!({})).unwrap().to_string();
    for part in [json!(pic).to_string(), "Broken Band".into(), "../doc-brr-away/near.png".into()] {
        assert!(unconfined.contains(&part), "{part}: {unconfined}");
    }
    let roots = crate::file_access::AutomationRoots::new(&[&home.0], &[]).unwrap().unwrap();
    let model = crate::file_access::confine(Some(&roots), || s.execute("document.json", &json!({}))).unwrap();
    let text = model.to_string();
    assert!(!text.contains("doc-brr-away") && !text.contains("Broken Band"), "{text}");
    assert!(text.contains("\"path\":\"photo.png\"") && text.contains("Photo Band"), "{text}");
    assert!(text.contains(&json!(near_pic).to_string()), "{text}");
    // The document keeps its brushes and links.
    let stored = s.doc().unwrap().doc.unknown.get(vectorcraft_brush::DOC_KEY).unwrap().to_string();
    assert!(stored.contains("Broken Band") && stored.contains(&json!(pic).to_string()), "{stored}");
}

/// Save As reads its defaults from the catalog; using them must retain current editable links.
#[test]
fn native_save_catalog_defaults_keep_placed_documents_editable() {
    for missing in [false, true] {
        let dir = Folder::new(if missing { "native-default-missing" } else { "native-default-linked" });
        let src = dir.file("logo.vectorcraft");
        star_source(&src, if missing { "native-default-missing" } else { "native-default-linked" });
        let mut s = session();
        let id = place(&mut s, &src);
        let original = placed(&s, id);
        if missing {
            std::fs::remove_file(&src).unwrap();
        }
        let options = s.execute("file.formatOptions", &json!({"format": "vectorcraft"})).unwrap();
        let saved = dir.file("default-options.vectorcraft");
        s.execute("document.save", &json!({"path": saved, "version": options["options"]["version"]["value"]})).unwrap();
        let bytes = std::fs::read(&saved).unwrap();
        let native = vectorcraft_format::load(&bytes).unwrap();
        let mut written = original.clone();
        // Native saves record a sibling link relative to the destination as well as its
        // absolute path. This is relocation metadata, not a change to the placed object.
        written.link.relative = Some("logo.vectorcraft".into());
        assert!(
            matches!(native.node(id).map(|n| &n.kind), Some(NodeKind::PlacedDocument(p)) if **p == written),
            "source missing: {missing}; saved: {:?}; expected: {written:?}",
            native.node(id)
        );
        assert_eq!(file_json(&bytes)["version"], vectorcraft_format::LIVE_STAR_SINCE);
        assert_eq!(placed(&s, id), original, "saving does not rewrite the live link");
        let mut reopened = Session::new();
        open(&mut reopened, &saved);
        assert_eq!(placed(&reopened, id).link.path, src);
        assert_eq!(reopened.execute("links.check", &json!({})).unwrap()["missing"], usize::from(missing));
    }
}

/// Generic and dedicated PDF exports share editable links and prepared drawn pages.
#[test]
fn pdf_editing_keeps_placed_links_separate_from_drawn_previews() {
    for missing in [true, false] {
        let dir = Folder::new(&format!("pdf-editable-links-{missing}"));
        let src = dir.file("logo.vectorcraft");
        star_source(&src, &format!("pdf-editable-links-{missing}"));
        settle(&src);
        let mut s = session();
        parent_star(&mut s);
        let id = place(&mut s, &src);
        s.execute("artboard.new", &json!({"x":600,"y":0,"width":100,"height":100})).unwrap();
        let parent = decode(&s.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap());
        if missing {
            std::fs::remove_file(&src).unwrap();
        }
        s.execute("document.open", &json!({"name": "parent.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&parent)})).unwrap();
        let original = placed(&s, id);
        assert!(s.doc().unwrap().doc.images[&original.key].is_proxy());
        let before = s.execute("document.json", &json!({})).unwrap();
        for command in ["document.serialize", "document.export", "document.save", "document.exportPdf"] {
            let out = s.execute(command, &json!({"format":"pdf","preserveEditing":true,"range":"all","thumbnails":false})).unwrap();
            let bytes = decode(&out);
            let editing = vectorcraft_pdf::editing(&bytes).unwrap();
            assert!(editing.intact);
            let native = vectorcraft_format::load(&editing.data).unwrap();
            assert!(matches!(&native.node(id).unwrap().kind, NodeKind::PlacedDocument(p) if **p == original), "{command}: discarded editable link");
            let (images, paths) = pdf_contents(&bytes);
            assert_eq!(images > 0, missing, "{command}: pages still draw previews or vectors");
            if !missing {
                assert!(paths > 0);
            }
            assert_eq!(
                out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("1 placed document output as its preview")),
                missing,
                "{out}"
            );
            let mut restored = Session::new();
            assert_eq!(
                restored.execute("document.open", &json!({"name":"editable.pdf","dataBase64":vectorcraft_format::base64_encode(&bytes)})).unwrap()["restored"],
                true
            );
            assert_eq!(placed(&restored, id), original);
            assert_eq!(restored.execute("links.check", &json!({})).unwrap()["missing"], usize::from(missing));
            assert_eq!(s.execute("document.json", &json!({})).unwrap(), before);
            if missing {
                let replacement = dir.file("replacement.vectorcraft");
                source(&replacement, 100.0, 50.0, BLUE, 1);
                assert_eq!(restored.execute("links.relink", &json!({"ids":[id.0],"path":replacement})).unwrap()["relinked"], json!([id.0]));
            }
        }
        for alias in ["PDF", ".pdf"] {
            let enc = cmd::fileio::encode_all(&s.doc().unwrap().doc, alias, &json!({"preserveEditing":true})).unwrap();
            let editing = vectorcraft_pdf::editing(&enc.files[0].1).unwrap();
            let native = vectorcraft_format::load(&editing.data).unwrap();
            assert!(matches!(&native.node(id).unwrap().kind, NodeKind::PlacedDocument(p) if **p == original), "{alias}");
        }
        for params in [json!({"format":"pdf","preserveEditing":false}), json!({"format":"pdf","preserveEditing":true,"range":"1"})] {
            let out = s.execute("document.serialize", &params).unwrap();
            let bytes = decode(&out);
            assert!(vectorcraft_pdf::editing(&bytes).is_none(), "{params}");
            assert_eq!(pdf_contents(&bytes).0 > 0, missing);
        }
    }
}

/// EPS draws hydrated artwork but carries the original link metadata with requested source bytes.
#[test]
fn eps_editing_keeps_placed_links_and_requested_source_bytes() {
    for missing in [true, false] {
        let dir = Folder::new(&format!("eps-editable-links-{missing}"));
        let src = dir.file("logo.vectorcraft");
        star_source(&src, &format!("eps-editable-links-{missing}"));
        settle(&src);
        let source_bytes = std::fs::read(&src).unwrap();
        let mut s = session();
        parent_star(&mut s);
        let id = place(&mut s, &src);
        let parent = decode(&s.execute("document.serialize", &json!({"format":"vectorcraft"})).unwrap());
        if missing {
            std::fs::remove_file(&src).unwrap();
        }
        s.execute("document.open", &json!({"name":"parent.vectorcraft","dataBase64":vectorcraft_format::base64_encode(&parent)})).unwrap();
        let original = placed(&s, id);
        assert!(s.doc().unwrap().doc.images[&original.key].is_proxy());
        let before = s.execute("document.json", &json!({})).unwrap();
        for include_linked in [false, true] {
            let params = json!({"format":"eps","includeLinkedFiles":include_linked,"previewFormat":"none","thumbnails":false});
            for command in ["document.serialize", "document.export", "document.exportEps"] {
                let out = s.execute(command, &params).unwrap();
                let bytes = decode(&out);
                let raw = vectorcraft_eps::native(&bytes).unwrap();
                let native = vectorcraft_format::load(&raw).unwrap();
                assert!(
                    matches!(&native.node(id).unwrap().kind, NodeKind::PlacedDocument(p) if **p == original),
                    "{command}/{missing}/{include_linked}: editable link lost"
                );
                let blob = &native.images[&original.key];
                assert_eq!(blob.is_proxy(), missing || !include_linked);
                if !missing && include_linked {
                    assert_eq!(blob.bytes.as_slice(), source_bytes.as_slice());
                }
                assert_eq!(
                    out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("1 placed document output as its preview")),
                    missing,
                    "{out}"
                );
                // Read the printed page, independently of the native editing attachment.
                let drawn = vectorcraft_eps::import_with(&bytes, false).unwrap();
                assert!(!drawn.preview);
                let (mut images, mut paths) = (0, 0);
                drawn.document.walk(|n| match n.kind {
                    NodeKind::Image(_) => images += 1,
                    NodeKind::Path { .. } | NodeKind::Compound { .. } => paths += 1,
                    _ => {}
                });
                assert_eq!(images > 0, missing, "{command}: drawn output uses vectors or the preview");
                if !missing {
                    assert!(paths > 0);
                }
                let mut restored = Session::new();
                assert_eq!(
                    restored
                        .execute("document.open", &json!({"name":"editable.eps","dataBase64":vectorcraft_format::base64_encode(&bytes)}))
                        .unwrap()["restored"],
                    true
                );
                assert_eq!(placed(&restored, id), original);
                assert_eq!(restored.execute("links.check", &json!({})).unwrap()["missing"], usize::from(missing));
                assert_eq!(s.execute("document.json", &json!({})).unwrap(), before);
                if missing {
                    let replacement = dir.file("replacement.vectorcraft");
                    source(&replacement, 100.0, 50.0, BLUE, 1);
                    assert_eq!(restored.execute("links.relink", &json!({"ids":[id.0],"path":replacement})).unwrap()["relinked"], json!([id.0]));
                }
            }
        }
        for alias in ["EPS", ".eps"] {
            let enc = cmd::fileio::encode_all(&s.doc().unwrap().doc, alias, &json!({"previewFormat":"none","thumbnails":false})).unwrap();
            let native = vectorcraft_format::load(&vectorcraft_eps::native(&enc.files[0].1).unwrap()).unwrap();
            assert!(matches!(&native.node(id).unwrap().kind, NodeKind::PlacedDocument(p) if **p == original), "{alias}");
        }
    }
}

/// An SVG's editing attachment keeps links even when its visible output must use previews.
#[test]
fn svg_editing_keeps_placed_links_separate_from_drawn_previews() {
    for missing in [true, false] {
        let dir = Folder::new(&format!("svg-editable-links-{missing}"));
        let src = dir.file("logo.vectorcraft");
        star_source(&src, &format!("svg-editable-links-{missing}"));
        settle(&src);
        let mut s = session();
        parent_star(&mut s);
        let id = place(&mut s, &src);
        let parent = decode(&s.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap());
        if missing {
            std::fs::remove_file(&src).unwrap();
        }
        s.execute("document.open", &json!({"name": "parent.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&parent)})).unwrap();
        let original = placed(&s, id);
        assert!(s.doc().unwrap().doc.images[&original.key].is_proxy());
        let before = s.execute("document.json", &json!({})).unwrap();
        for format in ["svg", "svgz"] {
            for command in ["document.serialize", "document.export", "document.save"] {
                let out = s.execute(command, &json!({"format": format, "svg": {"preserveEditing": true, "range": "1"}})).unwrap();
                let bytes = out
                    .get("dataBase64")
                    .map(|b| vectorcraft_format::base64_decode(b.as_str().unwrap()).unwrap())
                    .unwrap_or_else(|| out["text"].as_str().unwrap().as_bytes().to_vec());
                let text = vectorcraft_svg::text_of(&bytes).unwrap();
                assert_eq!(text.contains("<image"), missing, "{format}/{command}: {text}");
                assert_eq!(
                    out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("1 placed document output as its preview")),
                    missing,
                    "{out}"
                );
                let mut restored = Session::new();
                let opened = restored
                    .execute("document.open", &json!({"name": format!("editable.{format}"), "dataBase64": vectorcraft_format::base64_encode(&bytes)}))
                    .unwrap();
                assert_eq!(opened["restored"], true, "{opened}");
                eprintln!("SVG_EDITING_RESTORED_READY missing={missing} format={format} command={command}");
                assert_eq!(placed(&restored, id), original, "{format}/{command}: link or transform lost");
                assert_eq!(restored.execute("links.check", &json!({})).unwrap()["missing"], usize::from(missing));
                assert_eq!(s.execute("document.json", &json!({})).unwrap(), before, "source unchanged");
                if missing {
                    let replacement = dir.file("replacement.vectorcraft");
                    source(&replacement, 100.0, 50.0, BLUE, 1);
                    assert_eq!(restored.execute("links.relink", &json!({"ids": [id.0], "path": replacement})).unwrap()["relinked"], json!([id.0]));
                    assert_eq!(placed(&restored, id).link.path, replacement);
                }
            }
            let out = s.execute("document.serialize", &json!({"format": format, "preserveEditing": false})).unwrap();
            let bytes = out
                .get("dataBase64")
                .map(|b| vectorcraft_format::base64_decode(b.as_str().unwrap()).unwrap())
                .unwrap_or_else(|| out["text"].as_str().unwrap().as_bytes().to_vec());
            assert_eq!(vectorcraft_svg::text_of(&bytes).unwrap().contains("<image"), missing);
            let mut reopened = Session::new();
            assert_eq!(
                reopened
                    .execute("document.open", &json!({"name": format!("plain.{format}"), "dataBase64": vectorcraft_format::base64_encode(&bytes)}))
                    .unwrap()["restored"],
                false
            );
        }
        // Dot and case aliases must reach the same original/prepared document boundary.
        for alias in ["SVG", ".svg", "SVGZ"] {
            let enc = cmd::fileio::encode_all(&s.doc().unwrap().doc, alias, &json!({"preserveEditing": true})).unwrap();
            let format = cmd::fileio::format(alias).unwrap().id;
            let mut restored = Session::new();
            restored
                .execute(
                    "document.open",
                    &json!({"name": format!("alias.{format}"), "dataBase64": vectorcraft_format::base64_encode(&enc.files[0].1)}),
                )
                .unwrap();
            assert_eq!(placed(&restored, id), original, "{alias}");
        }
    }
}

/// Resource names in stored brush art belong to the placed file, including when the host
/// defines the same names. Missing source definitions must not borrow the host's art.
#[test]
fn flattening_regression_brush_resources_stay_with_the_placed_file() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-brush-resources");
    for resource in ["symbol", "pattern", "image"] {
        let src = dir.file(&format!("{resource}.vectorcraft"));
        let mut d = Document::new(100.0, 50.0);
        let rect = Rect::new(0.0, 0.0, 100.0, 20.0);
        let red = Node::path(d.alloc_id(), shapes::rectangle(rect), look(RED));
        d.symbols.push(vectorcraft_doc::Symbol { name: "Shared".into(), art: Arc::new(red.clone()), dynamic: false });
        d.patterns.push(vectorcraft_doc::PatternDef::new("Shared", vec![Arc::new(red)]));
        d.images.insert("pic".into(), flatten_image(255));
        let art = match resource {
            "symbol" => {
                let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Shared".into(), xf: Default::default() });
                let bounds = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::None, Paint::None, 0.0));
                Node::group(d.alloc_id(), vec![Arc::new(bounds), Arc::new(instance)])
            }
            "pattern" => Node::path(
                d.alloc_id(),
                shapes::rectangle(rect),
                Appearance::basic(Paint::Pattern { pattern: "Shared".into(), xf: Default::default() }, Paint::None, 0.0),
            ),
            _ => flatten_image_node(d.alloc_id(), rect),
        };
        vectorcraft_brush::store(
            &mut d,
            &[vectorcraft_brush::Brush {
                name: "Resource stroke".into(),
                kind: vectorcraft_brush::BrushKind::Scatter(vectorcraft_brush::Scatter {
                    art,
                    colorization: vectorcraft_brush::Colorization::None,
                    ..Default::default()
                }),
            }],
        );
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(200, 30, 30)), 1.0);
        appearance.stroke_mut().unwrap().brush = Some("Resource stroke".into());
        let stroke = Node::path(d.alloc_id(), shapes::line(craft_geom::Point::new(0.0, 25.0), craft_geom::Point::new(100.0, 25.0)), appearance);
        d.insert(Some(d.layers[0].id), 0, stroke).unwrap();
        for missing in [false, true] {
            let mut file = d.clone();
            if missing {
                file.symbols.clear();
                file.patterns.clear();
                file.images.clear();
            }
            write(&src, &vectorcraft_format::save_file(&file));
            let mut s = session();
            let host = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let blue = Node::path(host.alloc_id(), shapes::rectangle(rect), look(BLUE));
            host.symbols.push(vectorcraft_doc::Symbol { name: "Shared".into(), art: Arc::new(blue.clone()), dynamic: false });
            host.patterns.push(vectorcraft_doc::PatternDef::new("Shared", vec![Arc::new(blue)]));
            host.images.insert("pic".into(), flatten_image(128));
            let id = place(&mut s, &src);
            let over = see_through_rect(&mut s, 220.0);
            let before = picture(&s);
            if !missing {
                let pixel = &before[(150 * 400 + 200) * 4..][..4];
                assert!(pixel[0] > pixel[2], "the source brush paints red: {resource}, {pixel:?}");
            }
            s.execute("object.flattenTransparency", &json!({"ids": [id.0, over]})).unwrap();
            let after = picture(&s);
            let offset = (150 * 400 + 200) * 4;
            assert!(
                near([before[offset], before[offset + 1], before[offset + 2]], [after[offset], after[offset + 1], after[offset + 2]]),
                "the brush keeps its center color: {resource}, missing {missing}"
            );
            assert!(changed(&before, &after) < 0.01, "{resource}, missing {missing}");
        }
    }
}

#[test]
fn flattening_regression_coverage_keeps_baked_image_resources() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-coverage-baked-images");
    for adjusted in [false, true] {
        let src = dir.file(&format!("image-{adjusted}.vectorcraft"));
        let mut d = Document::new(100.0, 50.0);
        d.images.insert("pic".into(), flatten_image(255));
        let mut n = flatten_image_node(d.alloc_id(), Rect::new(0.0, 0.0, 100.0, 50.0));
        n.opacity = 0.25;
        if adjusted {
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true });
        }
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
        let mut s = session();
        let id = place(&mut s, &src);
        let before = picture(&s);
        let result = s.execute("object.flattenTransparency", &json!({"ids": [id.0], "preset": "high", "lineArtPpi": 144})).unwrap();
        assert!(result["rasterized"].as_u64().unwrap() > 0, "{result}");
        assert!(changed(&before, &picture(&s)) < 0.005, "adjusted {adjusted}");
    }
}

#[test]
fn flattening_regression_coverage_keeps_prepared_pattern_resources() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-coverage-prepared-patterns");
    let src = dir.file("tile.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(RED));
    vectorcraft_brush::store(
        &mut d,
        &[vectorcraft_brush::Brush {
            name: "Tile brush".into(),
            kind: vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush {
                art,
                colorization: vectorcraft_brush::Colorization::None,
                ..Default::default()
            }),
        }],
    );
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(200, 30, 30)), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("Tile brush".into());
    let tile = Node::path(d.alloc_id(), shapes::line(craft_geom::Point::new(0.0, 25.0), craft_geom::Point::new(100.0, 25.0)), appearance);
    let mut pattern = vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]);
    pattern.tile = Rect::new(0.0, 0.0, 100.0, 50.0);
    d.patterns.push(pattern);
    let mut shape = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)),
        Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0),
    );
    // The pattern itself is opaque and remains a pattern fill when its parent is flattened.
    shape.opacity = 0.25;
    d.insert(Some(d.layers[0].id), 0, shape).unwrap();
    write(&src, &vectorcraft_format::save_file(&d));
    for conflicting in [false, true] {
        let mut s = session();
        if conflicting {
            vectorcraft_brush::store(
                Arc::make_mut(&mut s.doc_mut().unwrap().doc),
                &[vectorcraft_brush::Brush { name: "Tile brush".into(), kind: vectorcraft_brush::BrushKind::Calligraphic(Default::default()) }],
            );
        }
        let id = place(&mut s, &src);
        let before = picture(&s);
        let ink = |pixels: &[u8]| pixels.as_chunks::<4>().0.iter().map(|p| f64::from(p[0].saturating_sub(p[1]))).sum::<f64>();
        assert!(ink(&before) > 0.0, "the source brush paints visible red artwork");
        let result = s.execute("object.flattenTransparency", &json!({"ids": [id.0], "preset": "high", "lineArtPpi": 144})).unwrap();
        assert!(result["rasterized"].as_u64().unwrap() > 0, "{result}");
        let after = picture(&s);
        assert!(ink(&after) > ink(&before) * 0.9, "coverage keeps the brush's painted area: conflicting {conflicting}");
        assert!(changed(&before, &after) < 0.005, "conflicting {conflicting}");
    }
}

/// The see-through brush on the frame of the area type that a clipping layer clips by is flattened
/// in files without transparency.
#[test]
fn a_see_through_brush_on_the_frame_of_clipping_type_flattens() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for pale in [true, false] {
        let mut s = session();
        let params = json!({"x": 100, "y": 100, "size": 48, "area": {"width": 200, "height": 100}, "text": "H"});
        let id = vectorcraft_doc::NodeId(s.execute("text.create", &params).unwrap()["id"].as_u64().unwrap());
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut text = d.node(id).unwrap().clone();
        let brushed = pale_brushed(d, if pale { 0.5 } else { 1.0 }, shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)));
        let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
        t.type_path_paint = Some(Box::new((*brushed.appearance).clone()));
        let clipped = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(BLUE));
        let l = Arc::make_mut(&mut d.layers[0]);
        *l.children_mut().unwrap() = vec![Arc::new(text), Arc::new(clipped)];
        l.set_clips(true);
        let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false})).unwrap();
        assert_eq!(warns_flattened(&v), pale, "see-through {pale}: {:?}", v["warnings"]);
        let (page, _) = cmd::fileio::page_document(&decode(&v), 0, &Default::default()).unwrap();
        assert!(!page.layers.iter().any(|l| l.shows_transparency()), "see-through {pale}");
        let after = vectorcraft_render::Renderer::new().render_region(&page, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixels;
        // In the brush art above the frame.
        let expected = if pale { RED.map(|c| c.midpoint(255)) } else { RED };
        for image in [&picture(&s), &after] {
            assert!(near(picture_at(image, 200, 90), expected), "see-through {pale}: {:?}", picture_at(image, 200, 90));
        }
    }
}

/// What the clipping path of a clipping layer or a clip group paints with transparency of its own is
/// flattened in files without transparency, a shadow outside the path included. Paint that is
/// opaque once its geometry effects are applied, a clipping path that paints nothing and a hidden
/// one need no flattening.
#[test]
fn see_through_paint_of_clipping_paths_flattens_in_files_without_transparency() {
    use vectorcraft_color::{BlendMode, Gradient, GradientKind, GradientPaint, GradientStop};
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let red = || Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let see_through = ["stroke", "object", "blend", "fill", "gradient", "shadow", "stroke shadow", "frame"];
    let plain = ["opaque", "round corners", "unpainted", "hidden"];
    let kinds = see_through.map(|k| (k, true)).into_iter().chain(plain.map(|k| (k, false)));
    for ((kind, flattens), layer) in kinds.flat_map(|k| [(k, true), (k, false)]) {
        // A clip group is planned with the opacity of its clipping path, painted or not.
        if kind == "unpainted" && !layer {
            continue;
        }
        let case = format!("{kind}, clipping layer {layer}");
        let mut s = session();
        let rect = Rect::new(100.0, 100.0, 300.0, 200.0);
        let frame = (kind == "frame").then(|| {
            let params = json!({"x": 100, "y": 100, "size": 48, "area": {"width": 200, "height": 100}, "text": "H"});
            let id = vectorcraft_doc::NodeId(s.execute("text.create", &params).unwrap()["id"].as_u64().unwrap());
            s.doc().unwrap().doc.node(id).unwrap().clone()
        });
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut clip = match kind {
            "fill" => Node::path(d.alloc_id(), shapes::rectangle(rect), look(RED)),
            "gradient" => {
                let mut stops = vec![GradientStop::new(0.0, Color::rgb8(RED[0], RED[1], RED[2])), GradientStop::new(1.0, Color::BLACK)];
                stops[1].opacity = 0.0;
                let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
                Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(paint, Paint::None, 0.0))
            }
            "unpainted" => Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::None, Paint::None, 0.0)),
            _ => Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::None, red(), 20.0)),
        };
        match kind {
            "stroke" | "hidden" => clip.appearance.stroke_mut().unwrap().opacity = 0.5,
            "fill" => clip.appearance.fill_mut().unwrap().opacity = 0.5,
            "object" | "unpainted" => clip.opacity = 0.5,
            "blend" => clip.blend = BlendMode::Multiply,
            "shadow" => clip.appearance.effects.push(effect("stylize.dropShadow", json!({"x": 0, "y": -40, "blur": 0, "opacity": 50}))),
            "stroke shadow" => {
                let shadow = effect("stylize.dropShadow", json!({"x": 0, "y": -40, "blur": 0, "opacity": 50}));
                clip.appearance.stroke_mut().unwrap().effects.push(shadow);
            }
            "round corners" => clip.appearance.effects.push(effect("stylize.roundCorners", json!({"radius": 10}))),
            _ => {}
        }
        clip.visible = kind != "hidden";
        clip.set_clipping_path(true);
        if let Some(mut text) = frame {
            let NodeKind::Text(t) = &mut text.kind else { panic!("text fixture") };
            let mut paint = look(RED);
            paint.fill_mut().unwrap().opacity = 0.5;
            t.type_path_paint = Some(Box::new(paint));
            clip = text;
        }
        // The clipped art leaves the top of the clipping path open.
        let clipped = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 125.0, 400.0, 300.0)), look(BLUE));
        let mut children = vec![Arc::new(clip), Arc::new(clipped)];
        if !layer {
            children = vec![Arc::new(Node::new(d.alloc_id(), NodeKind::Group { children, clip: true }))];
        }
        let l = Arc::make_mut(&mut d.layers[0]);
        *l.children_mut().unwrap() = children;
        l.set_clips(layer);
        let before = picture(&s);
        let params = json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"lineArtPpi": 144, "gradientPpi": 144}});
        let v = s.execute("document.exportPdf", &params).unwrap();
        assert_eq!(warns_flattened(&v), flattens, "{case}: {:?}", v["warnings"]);
        let (page, _) = cmd::fileio::page_document(&decode(&v), 0, &Default::default()).unwrap();
        assert!(!page.layers.iter().any(|l| l.shows_transparency()), "{case}");
        let after = vectorcraft_render::Renderer::new().render_region(&page, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixels;
        // The shadow above the path, its stroke on both sides of the top edge, the open part, the
        // clipped art, the stroke on both sides of the bottom edge, and clear of it all.
        for (x, y) in [(200, 60), (200, 95), (200, 105), (200, 118), (200, 140), (200, 195), (200, 205), (20, 20)] {
            let (before, after) = (picture_at(&before, x, y), picture_at(&after, x, y));
            assert!(near(before, after), "{case}: {before:?} on the canvas and {after:?} in the file at {x}, {y}");
        }
        if kind.ends_with("shadow") {
            assert!(near(picture_at(&after, 200, 60), [128; 3]), "{case}: {:?}", picture_at(&after, 200, 60));
        }
        if kind == "stroke" {
            for (command, params) in
                [("document.exportEps", json!({"previewFormat": "none", "thumbnails": false})), ("file.print", json!({"format": "postscript"}))]
            {
                let v = s.execute(command, &params).unwrap();
                assert!(warns_flattened(&v), "{command}, {case}: {:?}", v["warnings"]);
            }
        }
    }
}

/// See-through art in a clipping layer whose clipping path has an opaque stroke with a geometry
/// effect is flattened as paths: the stroke needs no flattening, so the layer is not drawn into an
/// image with it.
#[test]
fn an_opaque_reshaped_stroke_of_a_clipping_layer_keeps_flattened_art_as_paths() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), stroke);
    let effect = vectorcraft_doc::Effect { id: "stylize.roundCorners".into(), params: json!({"radius": 10}), visible: true };
    clip.appearance.effects.push(effect);
    clip.set_clipping_path(true);
    let mut clipped = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(BLUE));
    clipped.opacity = 0.5;
    let l = Arc::make_mut(&mut d.layers[0]);
    *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(clipped)];
    l.set_clips(true);
    let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false})).unwrap();
    assert!(warns_flattened(&v), "{:?}", v["warnings"]);
    let (images, paths) = pdf_contents(&decode(&v));
    assert!(images == 0 && paths > 0, "{images} images and {paths} paths");
}

/// A see-through stroke without a width on the clipping path of a clipping layer paints nothing, so
/// see-through art in the layer is still flattened as paths.
#[test]
fn an_empty_see_through_stroke_of_a_clipping_layer_keeps_flattened_art_as_paths() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut strokes = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
    let mut empty = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0).stroke().unwrap().clone();
    empty.opacity = 0.5;
    strokes.items.push(vectorcraft_doc::AppearanceItem::Stroke(empty));
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), strokes);
    clip.set_clipping_path(true);
    let mut clipped = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(BLUE));
    clipped.opacity = 0.5;
    let l = Arc::make_mut(&mut d.layers[0]);
    *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(clipped)];
    l.set_clips(true);
    let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false})).unwrap();
    assert!(warns_flattened(&v), "{:?}", v["warnings"]);
    let (images, paths) = pdf_contents(&decode(&v));
    assert!(images == 0 && paths > 0, "{images} images and {paths} paths");
}

/// Flatten Transparency and the Flattener Preview count the see-through brush of a clip group's
/// clipping path, and the result keeps the part of the brush art outside the path. A clip group that
/// is a clipping path itself paints nothing.
#[test]
fn flattening_a_clip_group_includes_the_see_through_brush_of_its_clipping_path() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for (pale, painted) in [(true, true), (false, true), (true, false)] {
        let case = format!("see-through {pale}, painted {painted}");
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut clip = pale_brushed(d, if pale { 0.5 } else { 1.0 }, shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)));
        clip.set_clipping_path(true);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(BLUE));
        let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art.clone())], clip: true });
        if !painted {
            let art = Arc::new(d.reid(&art));
            group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(group), art], clip: true });
        }
        let id = group.id;
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        let counts = pale && painted;
        let preview = s.execute("flattener.preview", &json!({"ids": [id.0], "highlight": "transparentObjects"})).unwrap();
        assert_eq!(preview["counts"]["transparentObjects"].as_u64().unwrap() > 0, counts, "{case}: {preview}");
        let before = picture(&s);
        let r = s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
        assert_eq!(r["vector"].as_u64().unwrap() + r["rasterized"].as_u64().unwrap() > 0, counts, "{case}: {r}");
        let after = picture(&s);
        // In the brush art above the path, inside the path and clear of both.
        let brushed = if !painted {
            [255; 3]
        } else if pale {
            RED.map(|c| c.midpoint(255))
        } else {
            RED
        };
        for image in [&before, &after] {
            assert!(near(picture_at(image, 200, 90), brushed), "{case}: {:?}", picture_at(image, 200, 90));
            assert!(near(picture_at(image, 200, 150), BLUE), "{case}: {:?}", picture_at(image, 200, 150));
            assert!(near(picture_at(image, 20, 20), [255; 3]), "{case}: {:?}", picture_at(image, 20, 20));
        }
    }
}

/// Flatten Transparency and the Flattener Preview count what the clipping path of a clipping layer
/// paints with transparency when the path and the art of the layer are all targets. The layer then
/// becomes flat art that looks the same and stops clipping. Opaque paint and a locked object in the
/// layer leave the clipping path as it is.
#[test]
fn flattening_a_clipping_layer_includes_the_see_through_paint_of_its_clipping_path() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let kinds = [
        ("stroke", true),
        ("brush", true),
        ("opaque stroke", false),
        ("opaque brush", false),
        ("locked art", false),
        ("locked art in a group", false),
    ];
    for ((kind, flattens), named) in kinds.into_iter().flat_map(|k| [(k, true), (k, false)]) {
        let case = format!("{kind}, layer named {named}");
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let opacity = if kind.starts_with("opaque") { 1.0 } else { 0.5 };
        let rect = shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0));
        let mut clip = if kind.ends_with("brush") {
            pale_brushed(d, opacity, rect)
        } else {
            let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
            let mut path = Node::path(d.alloc_id(), rect, Appearance::basic(Paint::None, red, 20.0));
            path.appearance.stroke_mut().unwrap().opacity = opacity;
            path
        };
        clip.set_clipping_path(true);
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(BLUE));
        art.locked = kind.starts_with("locked art");
        if kind.ends_with("group") {
            art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        }
        let l = Arc::make_mut(&mut d.layers[0]);
        let layer = l.id;
        *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art)];
        l.set_clips(true);
        let source = d.clone();
        let mut targets = json!({"ids": [layer.0]});
        if !named {
            s.execute("select.all", &json!({})).unwrap();
            targets = json!({});
        }
        // The preview without ids is of the whole document.
        let mut params = targets.clone();
        params["highlight"] = json!("transparentObjects");
        let preview = s.execute("flattener.preview", &params).unwrap();
        assert_eq!(preview["counts"]["transparentObjects"], u64::from(flattens), "{case}: {preview}");
        let ids: Vec<Option<u64>> = preview["regions"].as_array().unwrap().iter().map(|r| r["id"].as_u64()).collect();
        assert_eq!(ids, if flattens { vec![Some(layer.0)] } else { vec![] }, "{case}: {preview}");
        let before = picture(&s);
        let r = s.execute("object.flattenTransparency", &targets);
        if kind == "locked art" {
            assert!(r.is_err(), "{case}: only locked art and a clipping path: {r:?}");
        } else {
            let r = r.unwrap();
            assert_eq!(r["vector"].as_u64().unwrap() + r["rasterized"].as_u64().unwrap() > 0, flattens, "{case}: {r}");
        }
        let d = &s.doc().unwrap().doc;
        if flattens {
            vectorcraft_testkit::invariants::check_document(d).unwrap();
            assert!(!d.node(layer).unwrap().clips(), "{case}");
            assert!(!d.layers.iter().any(|l| l.shows_transparency()), "{case}");
        } else {
            assert!(**d == source, "{case}: the document changed");
        }
        let after = picture(&s);
        // On the paint outside the path, in the clipped art and clear of both.
        let painted = if opacity < 1.0 { RED.map(|c| c.midpoint(255)) } else { RED };
        for image in [&before, &after] {
            for ((x, y), expected) in [((200, 95), painted), ((200, 150), BLUE), ((20, 20), [255; 3])] {
                let shown = picture_at(image, x, y);
                assert!(near(shown, expected), "{case}: {shown:?} at {x}, {y}");
            }
        }
    }
}

/// The Flattener Preview counts a clipping layer whose clipping type has characters filled or
/// stroked with a see-through pattern, which files without transparency flatten too, and leaves out
/// one whose pattern is opaque.
#[test]
fn flattening_a_clipping_layer_counts_patterned_type_clipping_paint() {
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for (pale, stroked) in [(true, false), (true, true), (false, false), (false, true)] {
        let case = format!("see-through {pale}, stroked {stroked}");
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut tile = Node::path(d.alloc_id(), shapes::rectangle(rect), look(RED));
        tile.opacity = if pale { 0.5 } else { 1.0 };
        let mut pattern = vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]);
        pattern.tile = rect;
        d.patterns.push(pattern);
        let paint = Paint::Pattern { pattern: "Tile".into(), xf: Default::default() };
        let (fill, stroke) = if stroked { (Paint::None, paint) } else { (paint, Paint::None) };
        let style =
            CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), size: 60.0, fill, stroke, stroke_width: 6.0, ..Default::default() };
        let mut clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point((100.0, 150.0).into(), "H", style))));
        clip.set_clipping_path(true);
        // The art ends in the letter. A fill that opaque art covers shows nowhere, and gives no warning.
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 300.0)), look(BLUE));
        let l = Arc::make_mut(&mut d.layers[0]);
        let layer = l.id;
        *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art)];
        l.set_clips(true);

        let preview = s.execute("flattener.preview", &json!({"ids": [layer.0], "highlight": "transparentObjects"})).unwrap();
        assert_eq!(preview["counts"]["transparentObjects"], u64::from(pale), "{case}: {preview}");
        assert_eq!(preview["counts"]["expandedPatterns"], u64::from(pale), "{case}: {preview}");
        let ids: Vec<Option<u64>> = preview["regions"].as_array().unwrap().iter().map(|r| r["id"].as_u64()).collect();
        assert_eq!(ids, if pale { vec![Some(layer.0)] } else { vec![] }, "{case}: {preview}");
        let v = s.execute("document.exportEps", &json!({"previewFormat": "none", "thumbnails": false})).unwrap();
        assert_eq!(warns_flattened(&v), pale, "{case}: {:?}", v["warnings"]);
    }
}

/// A clipping layer flattened with the paint of its clipping path keeps its ruler guides, its paths
/// made into guides and its hidden objects, those of its sublayers and groups too. Shown again, the
/// hidden objects are clipped as they were. The guides do not have to be targets.
#[test]
fn flattening_a_clipping_layer_keeps_its_hidden_objects_and_guides() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let green = [0, 160, 64];
    for named in [true, false] {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
        clip.appearance.stroke_mut().unwrap().opacity = 0.5;
        clip.set_clipping_path(true);
        let page = |d: &mut Document, color| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(color));
        let guide = |d: &mut Document| Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 10.0, angle: 0.0, artboard: None });
        // A see-through path made into a guide, clear of the places compared below.
        let guide_path = |d: &mut Document| {
            let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(120.0, 120.0, 140.0, 140.0)), look(green));
            let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("path fixture") };
            *guide = true;
            n.opacity = 0.5;
            n
        };
        let (art, mut grouped, mut inner, mut outer) = (page(d, BLUE), page(d, green), page(d, green), page(d, green));
        (grouped.visible, inner.visible, outer.visible) = (false, false, false);
        let hidden = [grouped.id, inner.id, outer.id];
        let paths = [guide_path(d), guide_path(d), guide_path(d)];
        let path_ids = paths.each_ref().map(|g| g.id);
        let [grouped_path, inner_path, outer_path] = paths.map(Arc::new);
        let group = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(grouped), grouped_path]);
        let targets = if named { json!([d.layers[0].id.0]) } else { json!([clip.id.0, group.id.0]) };
        let guides = [guide(d), guide(d)];
        let guide_ids = guides.each_ref().map(|g| g.id);
        let [inner_guide, outer_guide] = guides.map(Arc::new);
        let mut sublayer = Node::layer(d.alloc_id(), "Art", vectorcraft_doc::LayerColor::Preset(1));
        *sublayer.children_mut().unwrap() = vec![Arc::new(group), Arc::new(inner), inner_path, inner_guide];
        let l = Arc::make_mut(&mut d.layers[0]);
        let layer = l.id;
        *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(sublayer), Arc::new(outer), outer_path, outer_guide];
        l.set_clips(true);
        let preview = s.execute("flattener.preview", &json!({ "ids": targets })).unwrap();
        assert_eq!(preview["counts"]["transparentObjects"], 1, "the guides are not counted, layer named {named}: {preview}");
        let before = picture(&s);
        let r = s.execute("object.flattenTransparency", &json!({ "ids": targets })).unwrap();
        assert!(r["vector"].as_u64().unwrap() + r["rasterized"].as_u64().unwrap() > 0, "layer named {named}: {r}");
        let after = picture(&s);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        vectorcraft_testkit::invariants::check_document(d).unwrap();
        assert!(!d.node(layer).unwrap().clips());
        for id in guide_ids {
            assert_eq!(d.parent_of(id), Some(layer), "a ruler guide stays in the layer");
        }
        for id in path_ids {
            let n = d.node(id).expect("a path made into a guide stays");
            assert!(n.visible && matches!(n.kind, NodeKind::Path { guide: true, .. }));
            let holders = d.ancestry(id).unwrap();
            assert!(holders.iter().any(|a| d.node(*a).unwrap().clips()), "a path made into a guide stays clipped");
        }
        let kept = d.node(d.parent_of(hidden[2]).unwrap()).unwrap();
        assert_eq!(kept.clipping_path_index(), Some(kept.children().unwrap().len() - 1), "the clipping path lies on top");
        for (x, y) in [(200, 95), (200, 150), (20, 20)] {
            assert!(near(picture_at(&before, x, y), picture_at(&after, x, y)), "at {x}, {y}");
        }
        for id in hidden {
            for h in hidden {
                let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                let n = d.node_mut(h).expect("a hidden object stays");
                n.visible = h == id;
            }
            let shown = picture(&s);
            for ((x, y), expected) in [((200, 95), picture_at(&before, 200, 95)), ((200, 150), green), ((20, 20), [255; 3])] {
                assert!(near(picture_at(&shown, x, y), expected), "{:?} at {x}, {y}", picture_at(&shown, x, y));
            }
        }
    }
}

/// An Image Trace object in a flattened clipping layer is flattened whole: its hidden source image
/// is not kept as a hidden object of the layer.
#[test]
fn flattening_a_clipping_layer_flattens_an_image_trace_object_whole() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
    clip.appearance.stroke_mut().unwrap().opacity = 0.5;
    clip.set_clipping_path(true);
    let rect = Rect::new(0.0, 0.0, 400.0, 300.0);
    d.images.insert("pic".into(), flatten_image(255));
    let mut source = flatten_image_node(d.alloc_id(), rect);
    source.visible = false;
    let source_id = source.id;
    let art = Node::path(d.alloc_id(), shapes::rectangle(rect), look(BLUE));
    let mut trace = Node::group(d.alloc_id(), vec![Arc::new(source), Arc::new(art)]);
    trace.name = Some("Image Trace".into());
    trace.extras_mut().trace = Some(Box::new(json!({"preset": "Default", "params": {}})));
    let l = Arc::make_mut(&mut d.layers[0]);
    let layer = l.id;
    *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(trace)];
    l.set_clips(true);

    let r = s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
    assert!(r["vector"].as_u64().unwrap() + r["rasterized"].as_u64().unwrap() > 0, "{r}");
    let d = &s.doc().unwrap().doc;
    assert!(d.node(source_id).is_none(), "the source image goes with its Image Trace object");
    vectorcraft_testkit::invariants::check_document(d).unwrap();
}

/// Flatten Transparency ends the typing in progress before it plans, as an edit does, so the typing
/// is its own undo step when nothing is flattened too.
#[test]
fn flattening_ends_the_typing_first() {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 100, "y": 150, "text": "ab"})).unwrap()["id"].as_u64().unwrap();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    let b = s.doc().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id)], false).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, b.x1 - 1.0, b.center().y), v).unwrap();
    }
    s.tool_text("!", v).unwrap();
    assert!(s.typing_in_progress());
    for bad in [json!({"ids": "all"}), json!({"ids": [id], "trimInnerStrokeLobes": "yes"})] {
        assert!(s.execute("object.flattenTransparency", &bad).is_err(), "{bad}");
        assert!(s.typing_in_progress(), "a call that fails on its params leaves the typing in progress: {bad}");
    }
    let steps = s.active().unwrap().history.undo.len();
    let r = s.execute("object.flattenTransparency", &json!({"ids": [id]})).unwrap();
    assert_eq!((r["vector"].as_u64(), r["rasterized"].as_u64()), (Some(0), Some(0)), "opaque type stays: {r}");
    assert!(!s.typing_in_progress());
    let labels: Vec<String> = s.active().unwrap().history.undo.iter().map(|e| e.label.clone()).collect();
    assert_eq!((labels.len(), labels.last().map(String::as_str)), (steps + 1, Some("Typing")));
}

/// A clipping layer's own stroke is flattened with its clipped art and the paint of its clipping
/// path. Its hidden objects keep an unpainted clip group of their own.
#[test]
fn flattening_a_clipping_layer_keeps_its_own_stroke_with_the_clipped_art() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
    clip.appearance.stroke_mut().unwrap().opacity = 0.5;
    clip.set_clipping_path(true);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(BLUE));
    let mut hidden = d.reid(&art);
    hidden.visible = false;
    let hidden_id = hidden.id;
    let l = Arc::make_mut(&mut d.layers[0]);
    let layer = l.id;
    *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art), Arc::new(hidden)];
    l.set_clips(true);
    l.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 40.0).into();
    l.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.roundCorners".into(), params: json!({"radius": 10}), visible: true });
    let effects = l.appearance.effects.clone();
    let before = picture(&s);
    let r = s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
    assert!(r["vector"].as_u64().unwrap() + r["rasterized"].as_u64().unwrap() > 0, "{r}");
    let d = &s.doc().unwrap().doc;
    assert!(d.node(layer).unwrap().appearance.items.is_empty());
    let hidden_group = d.node(d.parent_of(hidden_id).unwrap()).unwrap();
    assert!(hidden_group.clips());
    assert!(hidden_group.appearance.items.is_empty());
    assert_eq!(hidden_group.appearance.effects, effects);
    let after = picture(&s);
    // Inside the layer's stroke alone, in the clipped art, just outside the clipping path's
    // stroke, and well outside all the paint.
    for image in [&before, &after] {
        for ((x, y), expected) in [((200, 115), [0; 3]), ((200, 150), BLUE), ((200, 85), [255; 3]), ((20, 20), [255; 3])] {
            let shown = picture_at(image, x, y);
            assert!(near(shown, expected), "{shown:?} at {x}, {y}");
        }
    }
}

/// The hidden objects of a group in a flattened clipping layer keep the stroke of that group when a
/// clip group in it has hidden objects too. The stroke does not paint the outline of that clip group
/// again.
#[test]
fn flattening_a_clipping_layer_keeps_the_stroke_of_a_group_on_its_hidden_objects() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    // The hidden object is in the group with the stroke, or in a group at 50% opacity in it. The stroke
    // is not in that group, so it stays solid.
    for nested in [false, true] {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
        clip.appearance.stroke_mut().unwrap().opacity = 0.5;
        clip.set_clipping_path(true);
        let green = [0, 160, 64];
        let boxed = |d: &mut Document, rect, color| Node::path(d.alloc_id(), shapes::rectangle(rect), look(color));
        let art = boxed(d, Rect::new(0.0, 0.0, 400.0, 300.0), BLUE);
        let mut hidden = boxed(d, Rect::new(140.0, 130.0, 180.0, 170.0), green);
        let mut clipped = boxed(d, Rect::new(200.0, 120.0, 280.0, 180.0), green);
        (hidden.visible, clipped.visible) = (false, false);
        let (hidden_id, clipped_id) = (hidden.id, clipped.id);
        let mut inner_clip = boxed(d, Rect::new(220.0, 130.0, 260.0, 170.0), green);
        inner_clip.appearance = Appearance::default().into();
        inner_clip.set_clipping_path(true);
        let shown = boxed(d, Rect::new(200.0, 120.0, 280.0, 180.0), RED);
        let mut clip_group = Node::group(d.alloc_id(), vec![Arc::new(inner_clip), Arc::new(shown), Arc::new(clipped)]);
        clip_group.set_clips(true);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(hidden), Arc::new(clip_group)]);
        if nested {
            group.opacity = 0.5;
            group = Node::group(d.alloc_id(), vec![Arc::new(group)]);
        }
        group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0).into();
        let l = Arc::make_mut(&mut d.layers[0]);
        let layer = l.id;
        *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art), Arc::new(group)];
        l.set_clips(true);
        // The picture with the hidden object of the group shown.
        let with_hidden = |s: &mut Session| {
            let show = |s: &mut Session, visible| Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(hidden_id).unwrap().visible = visible;
            show(s, true);
            let shown = picture(s);
            show(s, false);
            shown
        };
        let before = with_hidden(&mut s);
        let r = s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
        assert!(r["vector"].as_u64().unwrap() + r["rasterized"].as_u64().unwrap() > 0, "nested {nested}: {r}");
        let after = with_hidden(&mut s);
        // On the outer half of the stroke around the hidden object, in that object, on the stroke
        // around the clip group and in the art.
        let own = if nested { [0, 1, 2].map(|i| BLUE[i].midpoint(green[i])) } else { green };
        for image in [&before, &after] {
            for ((x, y), expected) in [((137, 150), [0; 3]), ((160, 150), own), ((217, 150), [0; 3]), ((195, 150), BLUE)] {
                let shown = picture_at(image, x, y);
                assert!(near(shown, expected), "nested {nested}: {shown:?} at {x}, {y}");
            }
        }
        let d = &s.doc().unwrap().doc;
        vectorcraft_testkit::invariants::check_document(d).unwrap();
        let holders = d.ancestry(d.parent_of(clipped_id).unwrap()).unwrap();
        let painting: Vec<_> = holders.iter().filter(|a| !d.node(**a).unwrap().appearance.items.is_empty()).collect();
        assert_eq!((holders.first(), painting.len()), (Some(&layer), 0), "nested {nested}: paint around the kept clip group");
    }
}

/// A clipping layer with a see-through stroke on its clipping path that holds a group with a black
/// stroke at 50% opacity, as `edit` changes it. The group holds a green box, a clip group that shows
/// a red box and holds a hidden one, and a second green box that overlaps the first one. Both green
/// boxes are hidden → the layer and the green boxes.
fn stroked_group_around_a_clip_group(
    edit: impl FnOnce(&mut Document, Node) -> Node,
) -> (Session, vectorcraft_doc::NodeId, [vectorcraft_doc::NodeId; 2]) {
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
    clip.appearance.stroke_mut().unwrap().opacity = 0.5;
    clip.set_clipping_path(true);
    let green = [0, 160, 64];
    let boxed = |d: &mut Document, rect, color| Node::path(d.alloc_id(), shapes::rectangle(rect), look(color));
    let art = boxed(d, Rect::new(0.0, 0.0, 400.0, 300.0), BLUE);
    let mut below = boxed(d, Rect::new(120.0, 130.0, 180.0, 170.0), green);
    let mut above = boxed(d, Rect::new(140.0, 130.0, 200.0, 170.0), green);
    let mut clipped = boxed(d, Rect::new(220.0, 120.0, 280.0, 180.0), green);
    (below.visible, above.visible, clipped.visible) = (false, false, false);
    let hidden = [below.id, above.id];
    let mut inner_clip = boxed(d, Rect::new(230.0, 130.0, 270.0, 170.0), green);
    inner_clip.appearance = Appearance::default().into();
    inner_clip.set_clipping_path(true);
    let shown = boxed(d, Rect::new(220.0, 120.0, 280.0, 180.0), RED);
    let mut clip_group = Node::group(d.alloc_id(), vec![Arc::new(inner_clip), Arc::new(shown), Arc::new(clipped)]);
    clip_group.set_clips(true);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(below), Arc::new(clip_group), Arc::new(above)]);
    group.opacity = 0.5;
    group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0).into();
    let group = edit(d, group);
    let l = Arc::make_mut(&mut d.layers[0]);
    let layer = l.id;
    *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art), Arc::new(group)];
    l.set_clips(true);
    (s, layer, hidden)
}

/// Hidden objects below and above a clip group in a stroked group at 50% opacity, in a flattened
/// clipping layer, still composite together: where they overlap once shown, the art below shows
/// through the opacity of the group once.
#[test]
fn flattening_a_clipping_layer_composites_the_hidden_objects_of_a_stroked_group_together() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let green = [0, 160, 64];
    let (mut s, layer, hidden) = stroked_group_around_a_clip_group(|_, group| group);
    let with_hidden = |s: &mut Session| {
        let show = |s: &mut Session, visible| {
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            for id in hidden {
                d.node_mut(id).unwrap().visible = visible;
            }
        };
        show(s, true);
        let shown = picture(s);
        show(s, false);
        shown
    };
    let before = with_hidden(&mut s);
    let r = s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
    assert!(r["vector"].as_u64().unwrap() + r["rasterized"].as_u64().unwrap() > 0, "{r}");
    let after = with_hidden(&mut s);
    // On the stroke around the lower object, in the overlap, and in the upper object alone.
    let half = |color: [u8; 3]| [0, 1, 2].map(|i| BLUE[i].midpoint(color[i]));
    for (picture, image) in [("before", &before), ("after", &after)] {
        for ((x, y), expected) in [((117, 150), half([0; 3])), ((160, 150), half(green)), ((190, 150), half(green))] {
            let shown = picture_at(image, x, y);
            assert!(near(shown, expected), "{picture}: {shown:?} at {x}, {y}");
        }
    }
    vectorcraft_testkit::invariants::check_document(&s.doc().unwrap().doc).unwrap();
}

/// The hidden objects of a stroked group with a Pathfinder effect, or a Transform effect that makes a
/// copy, in a flattened clipping layer, stay in a group that has both the stroke and the effect.
/// Pathfinder leaves out the strokes of the groups in its group, and the copies of Transform hide
/// parts of them.
#[test]
fn flattening_a_clipping_layer_keeps_the_stroke_of_a_group_next_to_its_effects() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for (effect, params) in [("pathfinder.add", json!({})), ("distort.transform", json!({"moveH": 20, "copies": 1}))] {
        let (mut s, layer, hidden) = stroked_group_around_a_clip_group(|_, mut group| {
            group.appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
            group
        });
        let r = s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
        assert!(r["vector"].as_u64().unwrap() + r["rasterized"].as_u64().unwrap() > 0, "{effect}: {r}");
        let d = &s.doc().unwrap().doc;
        for id in hidden {
            let holder = &d.node(d.parent_of(id).unwrap()).unwrap().appearance;
            let strokes = holder.items.iter().filter(|i| !i.is_fill()).count();
            assert_eq!((strokes, holder.effects.len()), (1, 1), "{effect}: the group around {id:?}");
        }
    }
}

/// Hidden objects nested almost as deep as a document allows do not stop a clipping layer from being
/// flattened, and the deepest one ends at the limit.
#[test]
fn flattening_a_clipping_layer_keeps_deep_hidden_objects_of_a_stroked_group() {
    use vectorcraft_doc::depth::MAX_DEPTH;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, layer, [below, _]) = stroked_group_around_a_clip_group(|d, mut group| {
        // The first box goes into a hidden group.
        let members = group.children_mut().unwrap();
        let mut holder = Node::group(d.alloc_id(), vec![members[0].clone()]);
        holder.visible = false;
        members[0] = Arc::new(holder);
        // The box is two levels deeper than the group, and the layer is the first level.
        for _ in 0..MAX_DEPTH - 5 {
            group = Node::group(d.alloc_id(), vec![Arc::new(group)]);
        }
        group
    });
    assert_eq!(s.doc().unwrap().doc.ancestry(below).unwrap().len(), MAX_DEPTH - 1);
    let r = s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
    assert!(r["vector"].as_u64().unwrap() + r["rasterized"].as_u64().unwrap() > 0, "{r}");
    assert_eq!(s.doc().unwrap().doc.ancestry(below).unwrap().len(), MAX_DEPTH);
}

/// The gradient that a group in a flattened clipping layer fills its art with keeps its place on a
/// hidden object of the group.
#[test]
fn flattening_a_clipping_layer_keeps_the_gradient_of_a_group_in_place_on_its_hidden_objects() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
    clip.appearance.stroke_mut().unwrap().opacity = 0.5;
    clip.set_clipping_path(true);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 160.0, 300.0, 180.0)), look(BLUE));
    let mut hidden = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(120.0, 120.0, 160.0, 150.0)), look(BLUE));
    hidden.visible = false;
    let hidden_id = hidden.id;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(hidden)]);
    // White to black from left to right, not placed: it fits the box of the group.
    let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
    group.appearance = Appearance::basic(gradient, Paint::None, 0.0).into();
    let l = Arc::make_mut(&mut d.layers[0]);
    let layer = l.id;
    *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(group)];
    l.set_clips(true);
    let with_hidden = |s: &mut Session| {
        let show = |s: &mut Session, visible| Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(hidden_id).unwrap().visible = visible;
        show(s, true);
        let shown = picture(s);
        show(s, false);
        shown
    };
    let before = with_hidden(&mut s);
    let r = s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
    assert!(r["vector"].as_u64().unwrap() + r["rasterized"].as_u64().unwrap() > 0, "{r}");
    let after = with_hidden(&mut s);
    // Near the left and right edges of the hidden object, which is in the light part of the gradient.
    for x in [125, 155] {
        let (was, is) = (picture_at(&before, x, 135), picture_at(&after, x, 135));
        assert!(was[0] > 128 && near(was, is), "{was:?} became {is:?} at {x}");
    }
}

/// The Flattener Preview of the whole document reports a clipping layer with a sublayer, and one with
/// a locked template sublayer that it leaves out, as one object with the layer's id. Flatten
/// Transparency and a preview that name the layer leave its clipping path as it is because of the
/// template sublayer.
#[test]
fn previewing_the_document_counts_a_clipping_layer_with_sublayers() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for is_template in [false, true] {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
        clip.appearance.stroke_mut().unwrap().opacity = 0.5;
        clip.set_clipping_path(true);
        let page = Rect::new(0.0, 0.0, 400.0, 300.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(page), look(BLUE));
        let traced = Node::path(d.alloc_id(), shapes::rectangle(page), look(RED));
        let mut sublayer = Node::layer(d.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(1));
        *sublayer.children_mut().unwrap() = vec![Arc::new(traced)];
        sublayer.locked = is_template;
        let NodeKind::Layer { template, .. } = &mut sublayer.kind else { panic!("layer fixture") };
        *template = is_template;
        let l = Arc::make_mut(&mut d.layers[0]);
        let layer = l.id;
        *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(sublayer), Arc::new(art)];
        l.set_clips(true);

        let preview = s.execute("flattener.preview", &json!({"highlight": "transparentObjects"})).unwrap();
        let ids: Vec<Option<u64>> = preview["regions"].as_array().unwrap().iter().map(|r| r["id"].as_u64()).collect();
        assert_eq!(ids, [Some(layer.0)], "template {is_template}: {preview}");

        let named = s.execute("flattener.preview", &json!({"ids": [layer.0]})).unwrap();
        assert_eq!(named["counts"]["transparentObjects"], u64::from(!is_template), "template {is_template}: {named}");
        s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(layer).unwrap().clips(), is_template, "template {is_template}");
    }
}

/// A visible sublayer with opacity in a clipping layer becomes part of the flat art, which looks as
/// before under the see-through stroke of the clipping path and next to it.
#[test]
fn flattening_a_clipping_layer_flattens_the_opacity_of_its_sublayers() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let black = Paint::solid(Color::BLACK);
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, black, 20.0));
    clip.appearance.stroke_mut().unwrap().opacity = 0.5;
    clip.set_clipping_path(true);
    let page = shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0));
    let art = Node::path(d.alloc_id(), page.clone(), look(RED));
    let over = Node::path(d.alloc_id(), page, look(BLUE));
    let mut pale = Node::layer(d.alloc_id(), "Pale", vectorcraft_doc::LayerColor::Preset(1));
    *pale.children_mut().unwrap() = vec![Arc::new(over)];
    pale.opacity = 0.5;
    let pale_id = pale.id;
    let l = Arc::make_mut(&mut d.layers[0]);
    let layer = l.id;
    *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art), Arc::new(pale)];
    l.set_clips(true);
    let before = picture(&s);

    s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(pale_id).is_none(), "the sublayer became flat art");
    assert!(!d.layers.iter().any(|l| l.shows_transparency()), "no transparency is left");
    let after = picture(&s);
    for (x, y) in [(20, 20), (200, 95), (200, 105), (200, 150)] {
        let (was, is) = (picture_at(&before, x, y), picture_at(&after, x, y));
        assert!(near(was, is), "{was:?} became {is:?} at {x}, {y}");
    }
}

/// An empty sublayer at 0% opacity. The layer that holds it keeps its own opacity and opacity mask
/// when it is flattened, instead of flattening with them as one object.
fn faint_sublayer(d: &mut Document) -> Arc<Node> {
    let mut faint = Node::layer(d.alloc_id(), "Faint", vectorcraft_doc::LayerColor::Preset(4));
    faint.opacity = 0.0;
    Arc::new(faint)
}

/// How many objects layer `id` holds directly, without its sublayers.
fn objects_in(d: &Document, id: vectorcraft_doc::NodeId) -> usize {
    d.node(id).unwrap().children().unwrap().iter().filter(|c| !c.is_layer()).count()
}

/// Art in a layer below a clipping layer that does not print, or that keeps its opacity or opacity
/// mask, stays in its own layer when both flatten with the paint of the clipping path.
#[test]
fn flattening_a_clipping_layer_leaves_the_art_below_in_its_layer() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for case in ["not printing", "opacity", "mask"] {
        let prints = case != "not printing";
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
        clip.appearance.stroke_mut().unwrap().opacity = 0.5;
        clip.set_clipping_path(true);
        let page = Rect::new(0.0, 0.0, 400.0, 300.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(page), look(RED));
        let below = Node::path(d.alloc_id(), shapes::rectangle(page), look(BLUE));
        let mut upper = Node::layer(d.alloc_id(), "Upper", vectorcraft_doc::LayerColor::Preset(1));
        *upper.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art)];
        upper.set_clips(true);
        let NodeKind::Layer { printable, .. } = &mut upper.kind else { panic!("layer fixture") };
        *printable = prints;
        match case {
            "opacity" => upper.opacity = 0.5,
            "mask" => {
                // The mask shows the left half of the layer.
                let shown = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 300.0)), look([255; 3]));
                upper.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shown, true)));
            }
            _ => {}
        }
        if prints {
            upper.children_mut().unwrap().push(faint_sublayer(d));
        }
        let (below_id, upper_id) = (below.id, upper.id);
        let l = Arc::make_mut(&mut d.layers[0]);
        let lower = l.id;
        *l.children_mut().unwrap() = vec![Arc::new(below)];
        d.layers.push(Arc::new(upper));
        let before = picture(&s);

        s.execute("object.flattenTransparency", &json!({"ids": [lower.0, upper_id.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert!(!d.node(upper_id).unwrap().clips(), "{case}: the clipping layer was flattened");
        assert_eq!(d.parent_of(below_id), Some(lower), "{case}: the art below keeps its layer");
        if prints {
            let after = picture(&s);
            for (x, y) in [(150, 95), (250, 95), (150, 150), (250, 150), (20, 20)] {
                assert!(near(picture_at(&before, x, y), picture_at(&after, x, y)), "{case}: at {x}, {y}");
            }
        }
    }
}

/// The art of a flattened clipping layer that does not print, or that keeps its opacity, stays in its
/// layer when see-through art in a plain layer above it is flattened too.
#[test]
fn flattening_a_clipping_layer_keeps_its_art_out_of_the_layer_above() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for prints in [false, true] {
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
        clip.appearance.stroke_mut().unwrap().opacity = 0.5;
        clip.set_clipping_path(true);
        let page = Rect::new(0.0, 0.0, 400.0, 300.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(page), look(BLUE));
        let mut above = Node::path(d.alloc_id(), shapes::rectangle(page), look(RED));
        above.opacity = 0.5;
        let above_id = above.id;
        let mut upper = Node::layer(d.alloc_id(), "Upper", vectorcraft_doc::LayerColor::Preset(1));
        *upper.children_mut().unwrap() = vec![Arc::new(above)];
        let upper_id = upper.id;
        let faint = faint_sublayer(d);
        let l = Arc::make_mut(&mut d.layers[0]);
        let lower = l.id;
        *l.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art)];
        l.set_clips(true);
        if prints {
            l.opacity = 0.5;
            l.children_mut().unwrap().push(faint);
        }
        let NodeKind::Layer { printable, .. } = &mut l.kind else { panic!("layer fixture") };
        *printable = prints;
        d.layers.push(Arc::new(upper));

        s.execute("object.flattenTransparency", &json!({"ids": [lower.0, upper_id.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert!(!d.node(lower).unwrap().clips(), "prints {prints}: the clipping layer was flattened");
        assert!(d.node(above_id).is_none(), "prints {prints}: the art above was flattened");
        for id in [lower, upper_id] {
            assert_eq!(objects_in(d, id), 1, "prints {prints}: each layer keeps flat art of its own");
        }
    }
}

/// Art below a flattened clipping layer stays in its own layer when that layer keeps its opacity, or
/// does not print. The latter also holds when the topmost art flattened with them is ordinary art in
/// a plain layer above.
#[test]
fn flattening_a_clipping_layer_under_other_art_leaves_the_art_below_in_its_layer() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for (prints, covered) in [(false, true), (false, false), (true, false)] {
        let case = format!("prints {prints}, covered {covered}");
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
        clip.appearance.stroke_mut().unwrap().opacity = 0.5;
        clip.set_clipping_path(true);
        let page = Rect::new(0.0, 0.0, 400.0, 300.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(page), look(RED));
        let below = Node::path(d.alloc_id(), shapes::rectangle(page), look(BLUE));
        let mut cover = Node::path(d.alloc_id(), shapes::rectangle(page), look(RED));
        cover.opacity = 0.5;
        let mut middle = Node::layer(d.alloc_id(), "Middle", vectorcraft_doc::LayerColor::Preset(1));
        *middle.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art)];
        middle.set_clips(true);
        let mut upper = Node::layer(d.alloc_id(), "Upper", vectorcraft_doc::LayerColor::Preset(2));
        *upper.children_mut().unwrap() = if covered { vec![Arc::new(cover)] } else { vec![] };
        let (below_id, middle_id, upper_id) = (below.id, middle.id, upper.id);
        let faint = faint_sublayer(d);
        let l = Arc::make_mut(&mut d.layers[0]);
        let lower = l.id;
        *l.children_mut().unwrap() = vec![Arc::new(below)];
        if prints {
            l.opacity = 0.5;
            l.children_mut().unwrap().push(faint);
        }
        let NodeKind::Layer { printable, .. } = &mut l.kind else { panic!("layer fixture") };
        *printable = prints;
        d.layers.extend([Arc::new(middle), Arc::new(upper)]);
        let before = picture(&s);

        s.execute("object.flattenTransparency", &json!({"ids": [lower.0, middle_id.0, upper_id.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert!(!d.node(middle_id).unwrap().clips(), "{case}: the clipping layer was flattened");
        assert_eq!(d.parent_of(below_id), Some(lower), "{case}: the art below keeps its layer");
        if prints {
            let after = picture(&s);
            for (x, y) in [(200, 95), (200, 150), (20, 20)] {
                assert!(near(picture_at(&before, x, y), picture_at(&after, x, y)), "{case}: at {x}, {y}");
            }
        }
    }
}

/// The fill of a clipping layer below a flattened one shows at full strength through the flat art,
/// behind the art of a sublayer that keeps its opacity.
#[test]
fn flattening_a_clipping_layer_draws_the_fill_below_behind_a_sublayer_with_opacity() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
    let page = shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0));
    let mut filled = Node::path(d.alloc_id(), page.clone(), look(BLUE));
    filled.set_clipping_path(true);
    let below = Node::path(d.alloc_id(), page.clone(), look(RED));
    let below_id = below.id;
    let mut pale = Node::layer(d.alloc_id(), "Pale", vectorcraft_doc::LayerColor::Preset(1));
    *pale.children_mut().unwrap() = vec![Arc::new(below), faint_sublayer(d)];
    pale.opacity = 0.5;
    let pale_id = pale.id;
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
    clip.appearance.stroke_mut().unwrap().opacity = 0.5;
    clip.set_clipping_path(true);
    let art = Node::path(d.alloc_id(), page, look(RED));
    let mut upper = Node::layer(d.alloc_id(), "Upper", vectorcraft_doc::LayerColor::Preset(2));
    *upper.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art)];
    upper.set_clips(true);
    let upper_id = upper.id;
    let l = Arc::make_mut(&mut d.layers[0]);
    let lower = l.id;
    *l.children_mut().unwrap() = vec![Arc::new(filled), Arc::new(pale)];
    l.set_clips(true);
    d.layers.push(Arc::new(upper));
    let before = picture(&s);

    s.execute("object.flattenTransparency", &json!({"ids": [lower.0, upper_id.0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(!d.node(upper_id).unwrap().clips(), "the clipping layer was flattened");
    assert_eq!(d.parent_of(below_id), Some(pale_id), "the art below keeps its layer");
    let after = picture(&s);
    for (x, y) in [(20, 20), (200, 95), (200, 150)] {
        let (was, is) = (picture_at(&before, x, y), picture_at(&after, x, y));
        assert!(near(was, is), "{was:?} became {is:?} at {x}, {y}");
    }
}

/// A clipping layer that keeps its opacity in another clipping layer keeps its art out of the sublayer
/// above it when art below the outer layer overlaps them too.
#[test]
fn flattening_a_nested_clipping_layer_keeps_its_art_out_of_the_sublayer_above() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
    let frame = shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0));
    let page = Rect::new(0.0, 0.0, 400.0, 300.0);
    let mut clip = Node::path(d.alloc_id(), frame.clone(), Appearance::basic(Paint::None, red, 20.0));
    clip.appearance.stroke_mut().unwrap().opacity = 0.5;
    clip.set_clipping_path(true);
    let art = Node::path(d.alloc_id(), shapes::rectangle(page), look(BLUE));
    let mut inner = Node::layer(d.alloc_id(), "Inner", vectorcraft_doc::LayerColor::Preset(1));
    *inner.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art), faint_sublayer(d)];
    inner.set_clips(true);
    inner.opacity = 0.5;
    let mut above = Node::path(d.alloc_id(), shapes::rectangle(page), look(RED));
    above.opacity = 0.5;
    let mut plain = Node::layer(d.alloc_id(), "Plain", vectorcraft_doc::LayerColor::Preset(2));
    // The fill of the outer clipping path keeps the art of the sublayers in the outer layer.
    let mut outer_clip = Node::path(d.alloc_id(), frame, look(BLUE));
    outer_clip.set_clipping_path(true);
    let below = Node::path(d.alloc_id(), shapes::rectangle(page), look(RED));
    let (inner_id, plain_id, above_id, below_id) = (inner.id, plain.id, above.id, below.id);
    *plain.children_mut().unwrap() = vec![Arc::new(above)];
    let mut outer = Node::layer(d.alloc_id(), "Outer", vectorcraft_doc::LayerColor::Preset(3));
    *outer.children_mut().unwrap() = vec![Arc::new(outer_clip), Arc::new(inner), Arc::new(plain)];
    outer.set_clips(true);
    let outer_id = outer.id;
    let l = Arc::make_mut(&mut d.layers[0]);
    let lower = l.id;
    *l.children_mut().unwrap() = vec![Arc::new(below)];
    d.layers.push(Arc::new(outer));
    let before = picture(&s);

    s.execute("object.flattenTransparency", &json!({"ids": [lower.0, outer_id.0]})).unwrap();
    // The fill of the outer clipping path is not drawn at the opacity of the inner layer.
    let after = picture(&s);
    for (x, y) in [(200, 150), (20, 20)] {
        assert!(near(picture_at(&before, x, y), picture_at(&after, x, y)), "at {x}, {y}");
    }
    let d = &s.doc().unwrap().doc;
    assert!(d.node(outer_id).unwrap().clips(), "the outer clipping path is opaque and stays");
    assert!(!d.node(inner_id).unwrap().clips(), "the inner clipping layer was flattened");
    assert_eq!(d.node(inner_id).unwrap().opacity, 0.5);
    assert!(d.node(above_id).is_none(), "the art above was flattened");
    for id in [inner_id, plain_id] {
        assert_eq!(objects_in(d, id), 1, "each sublayer keeps flat art of its own");
    }
    assert_eq!(d.parent_of(below_id), Some(lower), "the art below keeps its layer");
}

/// A clipping layer in another one is flattened with it when both clipping paths, on top of what they
/// clip, paint something see-through.
#[test]
fn flattening_a_clipping_layer_takes_in_the_clipping_layer_below_its_clipping_path() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let see_through_clip = |d: &mut Document, rect| {
        let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::None, red, 20.0));
        clip.appearance.stroke_mut().unwrap().opacity = 0.5;
        clip.set_clipping_path(true);
        Arc::new(clip)
    };
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 300.0)), look(BLUE));
    let mut inner = Node::layer(d.alloc_id(), "Inner", vectorcraft_doc::LayerColor::Preset(1));
    *inner.children_mut().unwrap() = vec![Arc::new(art), see_through_clip(d, Rect::new(150.0, 130.0, 250.0, 170.0))];
    inner.set_clips(true);
    let outer_clip = see_through_clip(d, Rect::new(100.0, 100.0, 300.0, 200.0));
    let l = Arc::make_mut(&mut d.layers[0]);
    let layer = l.id;
    *l.children_mut().unwrap() = vec![Arc::new(inner), outer_clip];
    l.set_clips(true);
    let preview = s.execute("flattener.preview", &json!({"ids": [layer.0]})).unwrap();
    assert_eq!(preview["counts"]["transparentObjects"], 1, "the inner layer counts with the outer one: {preview}");
    let before = picture(&s);
    s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
    let after = picture(&s);
    for (x, y) in [(200, 95), (200, 125), (200, 150), (20, 20)] {
        assert!(near(picture_at(&before, x, y), picture_at(&after, x, y)), "at {x}, {y}");
    }
    assert!(!s.doc().unwrap().doc.node(layer).unwrap().clips(), "the outer clipping layer was flattened");
}

/// Hidden sublayers, template and non-printing ones too, do not keep a clipping layer from being
/// flattened with the paint of its clipping path. They stay hidden, clipped and whole, with their
/// own settings.
#[test]
fn flattening_a_clipping_layer_keeps_hidden_sublayers_with_their_settings() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let red = Paint::solid(Color::rgb8(RED[0], RED[1], RED[2]));
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), Appearance::basic(Paint::None, red, 20.0));
    clip.appearance.stroke_mut().unwrap().opacity = 0.5;
    clip.set_clipping_path(true);
    let page = Rect::new(0.0, 0.0, 400.0, 300.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(page), look(BLUE));
    let mut hidden = |is_template: bool, prints: bool| {
        let held = Node::path(d.alloc_id(), shapes::rectangle(page), look(RED));
        let mut n = Node::layer(d.alloc_id(), "Hidden", vectorcraft_doc::LayerColor::Preset(1));
        *n.children_mut().unwrap() = vec![Arc::new(held)];
        n.visible = false;
        let NodeKind::Layer { template, printable, .. } = &mut n.kind else { panic!("layer fixture") };
        (*template, *printable) = (is_template, prints);
        n
    };
    let kept = [hidden(true, true), hidden(false, false)];
    let l = Arc::make_mut(&mut d.layers[0]);
    let layer = l.id;
    let [first, second] = kept.clone().map(Arc::new);
    *l.children_mut().unwrap() = vec![Arc::new(clip), first, second, Arc::new(art)];
    l.set_clips(true);

    let r = s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
    assert!(r["vector"].as_u64().unwrap() + r["rasterized"].as_u64().unwrap() > 0, "{r}");
    let d = &s.doc().unwrap().doc;
    vectorcraft_testkit::invariants::check_document(d).unwrap();
    assert!(!d.node(layer).unwrap().clips(), "the layer was flattened");
    for n in &kept {
        assert_eq!(d.node(n.id), Some(n), "a hidden sublayer stays as it was");
        let holders = d.ancestry(n.id).unwrap();
        assert!(holders.iter().any(|a| d.node(*a).unwrap().clips()), "a hidden sublayer stays clipped");
    }
}

/// A layer that Flatten Transparency or the Flattener Preview is given stands for the objects of its
/// sublayers too. A preview of the whole document reports a sublayer of a layer as one object.
#[test]
fn flattening_a_layer_includes_its_sublayers() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 200.0)), look(RED));
    art.opacity = 0.5;
    let id = art.id;
    let mut sublayer = Node::layer(d.alloc_id(), "Art", vectorcraft_doc::LayerColor::Preset(1));
    let sub = sublayer.id;
    *sublayer.children_mut().unwrap() = vec![Arc::new(art)];
    let l = Arc::make_mut(&mut d.layers[0]);
    let layer = l.id;
    *l.children_mut().unwrap() = vec![Arc::new(sublayer)];
    let whole = json!({"highlight": "transparentObjects"});
    let named = json!({"highlight": "transparentObjects", "ids": [layer.0]});
    for (params, reported) in [(whole, sub), (named, id)] {
        let preview = s.execute("flattener.preview", &params).unwrap();
        assert_eq!(preview["regions"][0]["id"], reported.0, "{preview}");
    }
    let r = s.execute("object.flattenTransparency", &json!({"ids": [layer.0]})).unwrap();
    assert!(r["vector"].as_u64().unwrap() > 0, "{r}");
    let d = &s.doc().unwrap().doc;
    assert!(d.node(id).is_none(), "the art was flattened");
    assert_eq!(d.node(sub).unwrap().children().unwrap().len(), 1, "the flat art takes its place in the sublayer");
}

/// Files leave template layers and sublayers out, so see-through art and see-through brushes on one
/// are not painted by the flattened art, and do not give the EPS warning when the flattening changes
/// other art: the outlined stroke here.
#[test]
fn flattening_for_files_leaves_out_template_layers() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let cases = [true, false].into_iter().flat_map(|b| [true, false].map(|s| (b, s))).flat_map(|(b, s)| [true, false].map(|t| (b, s, t)));
    for (brushed, sublayer, template) in cases {
        let case = format!("brush {brushed}, sublayer {sublayer}, template {template}");
        let mut s = session();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let line = shapes::line((100.0, 140.0).into(), (300.0, 160.0).into());
        let pale = if brushed {
            pale_brushed(d, 0.5, line.clone())
        } else {
            let mut pale = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 130.0, 300.0, 170.0)), look(RED));
            pale.opacity = 0.5;
            pale
        };
        let mut notes = Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { template: is_template, .. } = &mut notes.kind else { panic!("layer fixture") };
        *is_template = template;
        notes.children_mut().unwrap().push(Arc::new(pale));
        let stroke = Node::path(d.alloc_id(), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
        d.insert(Some(d.layers[0].id), 0, stroke).unwrap();
        if sublayer {
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(notes));
        } else {
            d.layers.push(Arc::new(notes));
        }
        let flattener = json!({"strokesToOutlines": true});
        let v = s.execute("document.exportEps", &json!({"previewFormat": "none", "thumbnails": false, "flattener": flattener})).unwrap();
        assert_eq!(warns_flattened(&v), !template, "{case}: {:?}", v["warnings"]);
        let v = s.execute("document.exportPdf", &json!({"compatibility": "1.3", "preserveEditing": false, "flattener": flattener})).unwrap();
        let (page, _) = cmd::fileio::page_document(&decode(&v), 0, &Default::default()).unwrap();
        // Clear of the outlined stroke, in the art of the layer.
        let pixel = vectorcraft_render::Renderer::new().render_region(&page, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixel(200, 140);
        let expected = if template { [255; 3] } else { RED.map(|c| c.midpoint(255)) };
        assert!(near([pixel[0], pixel[1], pixel[2]], expected), "{case}: {pixel:?}");
    }
}

#[test]
fn flattening_regression_planning_preserves_clip_geometry_and_paint() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-painted-clips");
    for paint in ["none", "stroke", "fill", "empty"] {
        let src = dir.file(&format!("clip-{paint}.vectorcraft"));
        let mut d = Document::new(100.0, 50.0);
        let clip_path = if paint == "empty" { Default::default() } else { shapes::rectangle(Rect::new(20.0, 10.0, 80.0, 40.0)) };
        let appearance = Appearance::basic(
            if paint == "fill" { Paint::solid(Color::rgb8(0, 0, 255)) } else { Paint::None },
            if paint == "stroke" { Paint::solid(Color::rgb8(0, 0, 255)) } else { Paint::None },
            4.0,
        );
        let clip = Node::path(d.alloc_id(), clip_path, appearance);
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look(RED));
        art.opacity = 0.5;
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
        let mut s = session();
        let id = place(&mut s, &src);
        let before = picture(&s);
        let result = s.execute("object.flattenTransparency", &json!({"ids": [id.0], "lineArtPpi": 72})).unwrap();
        let after = picture(&s);
        assert!(changed(&before, &after) < 0.005, "{paint}: {result}");
        if paint != "empty" {
            assert!(result["vector"].as_u64().unwrap() + result["rasterized"].as_u64().unwrap() > 0);
            let offset = (150 * 400 + 200) * 4;
            assert!(after[offset] > after[offset + 1], "the interior remains painted: {paint}");
            if paint == "stroke" {
                let edge = (150 * 400 + 170) * 4;
                assert!(after[edge + 2] > after[edge], "the clip's blue stroke remains visible");
            }
        }
    }
}

#[test]
fn flattening_regression_placed_retained_tiles_keep_faint_coverage() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-placed-retained-coverage");
    for (opacity, missing) in [(0.25, false), (1.0, false), (0.25, true)] {
        let src = dir.file(&format!("tile-{opacity}-{missing}.vectorcraft"));
        let mut d = Document::new(100.0, 50.0);
        let rect = Rect::new(0.0, 0.0, 100.0, 50.0);
        let mut tile = Node::path(d.alloc_id(), shapes::rectangle(rect), look(RED));
        tile.opacity = opacity;
        if opacity < 1.0 {
            tile.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true });
        }
        if !missing {
            let mut pattern = vectorcraft_doc::PatternDef::new("Retained", vec![Arc::new(tile)]);
            pattern.tile = rect;
            d.patterns.push(pattern);
        }
        let art = Node::path(
            d.alloc_id(),
            shapes::rectangle(rect),
            Appearance::basic(Paint::Pattern { pattern: "Retained".into(), xf: craft_geom::Affine::scale_non_uniform(1.5, 1.0) }, Paint::None, 0.0),
        );
        d.insert(Some(d.layers[0].id), 0, art).unwrap();
        write(&src, &vectorcraft_format::save_file(&d));
        for (preserve_alpha, symbol) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut s = session();
            let mut id = place(&mut s, &src);
            if symbol {
                s.select(|_, sel| sel.set([id])).unwrap();
                id = NodeId(s.execute("symbol.new", &json!({"name": "Retained placement"})).unwrap()["id"].as_u64().unwrap());
            }
            let region = Rect::new(0.0, 0.0, 400.0, 300.0);
            let before = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, !preserve_alpha);
            let out = s
                .execute("object.flattenTransparency", &json!({"ids": [id.0], "preset": "high", "lineArtPpi": 72, "preserveAlpha": preserve_alpha}))
                .unwrap();
            assert_eq!(out["rasterized"].as_u64().unwrap() > 0, opacity < 1.0 && !missing, "{out}");
            let after = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, !preserve_alpha);
            let (want, got) = (before.pixel(200, 150), after.pixel(200, 150));
            for (a, b) in want.into_iter().zip(got) {
                assert!(
                    a.abs_diff(b) <= 2,
                    "opacity {opacity}, missing {missing}, symbol {symbol}, preserveAlpha {preserve_alpha}: {want:?} != {got:?}"
                );
            }
        }
    }
}

#[test]
fn flattening_regression_unused_placed_swatches_do_not_choose_region_ink() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-unused-swatches");
    let spot = |color| vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(color), global: true, spot: true };
    let red = Color::rgb8(255, 0, 0);
    let src = dir.file("red.vectorcraft");
    strips_source(&src, &[spot(red)], &[Paint::Solid { color: red, swatch: Some("Ink".into()), tint: 1.0 }], 1.0);
    let other = dir.file("unused.vectorcraft");
    strips_source(&other, &[spot(Color::rgb8(0, 0, 255))], &[Paint::solid(Color::BLACK)], 1.0);
    for reverse in [false, true] {
        for host_conflict in [false, true] {
            let mut s = session();
            if host_conflict {
                Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.push(spot(Color::BLACK));
            }
            let (id, unused) = if reverse {
                let unused = s.execute("file.place", &json!({"path": other, "at": [600, 150]})).unwrap()["ids"][0].as_u64().unwrap();
                (place(&mut s, &src), unused)
            } else {
                let id = place(&mut s, &src);
                let unused = s.execute("file.place", &json!({"path": other, "at": [600, 150]})).unwrap()["ids"][0].as_u64().unwrap();
                (id, unused)
            };
            let over = see_through_rect(&mut s, 240.0);
            let result = s.execute("object.flattenTransparency", &json!({"ids": [id.0, over, unused]})).unwrap();
            assert!(result["vector"].as_u64().unwrap() > 0, "{result}");
            let d = &s.doc().unwrap().doc;
            let mut linked = false;
            d.walk(|n| {
                linked |= n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Solid { swatch: Some(name), .. } if name == "Ink"));
            });
            assert_eq!(linked, !host_conflict, "reverse {reverse}, host conflict {host_conflict}");
            assert_eq!(d.swatch("Ink"), Some(&spot(if host_conflict { Color::BLACK } else { red })));
            assert!(matches!(d.node(NodeId(unused)).unwrap().kind, NodeKind::PlacedDocument(_)));
        }
    }
    // Two affected files can also use the same name. Equal definitions share it;
    // a different definition keeps its numeric color without taking over the plate.
    for agree in [false, true] {
        let color = if agree { red } else { Color::rgb8(0, 0, 255) };
        let second = dir.file(&format!("used-{agree}.vectorcraft"));
        strips_source(&second, &[spot(color)], &[Paint::Solid { color, swatch: Some("Ink".into()), tint: 1.0 }], 1.0);
        let mut s = session();
        let first = place(&mut s, &src);
        let second = s.execute("file.place", &json!({"path": second, "at": [600, 150]})).unwrap()["ids"][0].as_u64().unwrap();
        let over = see_through_rect(&mut s, 240.0);
        let over_second = s.execute("shape.rectangle", &json!({"x": 640, "y": 100, "width": 20, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("transparency.set", &json!({"ids": [over_second], "opacity": 50})).unwrap();
        s.execute("object.flattenTransparency", &json!({"ids": [first.0, second, over, over_second]})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.swatch("Ink"), Some(&spot(red)));
        let mut linked = 0;
        let mut unlinked_second = false;
        d.walk(|n| {
            for item in &n.appearance.items {
                if let Paint::Solid { color: c, swatch, .. } = item.paint() {
                    linked += usize::from(swatch.as_deref() == Some("Ink"));
                    unlinked_second |= swatch.is_none() && *c == color;
                }
            }
        });
        assert_eq!(linked >= 2, agree, "matching definitions retain both links");
        assert_eq!(unlinked_second, !agree, "conflicting definitions keep their source color");
    }
    // An unresolved source link must not borrow another placement's definition.
    let orphan = dir.file("orphan.vectorcraft");
    strips_source(&orphan, &[], &[Paint::Solid { color: red, swatch: Some("Ink".into()), tint: 1.0 }], 1.0);
    let blue = Color::rgb8(0, 0, 255);
    let defined = dir.file("defined.vectorcraft");
    strips_source(&defined, &[spot(blue)], &[Paint::Solid { color: blue, swatch: Some("Ink".into()), tint: 1.0 }], 1.0);
    for host in [false, true] {
        let mut s = session();
        if host {
            Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.push(spot(blue));
        }
        let first = place(&mut s, &orphan);
        let read = vectorcraft_doc::placed_document::read_cached(&placed(&s, first)).unwrap();
        assert!(read.doc.swatch("Ink").is_none(), "the source has no definition");
        let mut unresolved = false;
        read.art.walk(&mut |n| {
            unresolved |= n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Solid { swatch: Some(name), .. } if name == "Ink"));
        });
        assert!(unresolved, "the fixture retains its unresolved link");
        let second = s.execute("file.place", &json!({"path": defined, "at": [600, 150]})).unwrap()["ids"][0].as_u64().unwrap();
        let over = see_through_rect(&mut s, 240.0);
        let over_second = s.execute("shape.rectangle", &json!({"x": 640, "y": 100, "width": 20, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("transparency.set", &json!({"ids": [over_second], "opacity": 50})).unwrap();
        s.execute("object.flattenTransparency", &json!({"ids": [first.0, second, over, over_second]})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.swatch("Ink"), Some(&spot(blue)));
        let mut red_region = false;
        let mut blue_link = false;
        d.walk(|n| {
            for item in &n.appearance.items {
                if let Paint::Solid { color, swatch, .. } = item.paint() {
                    if *color == red {
                        red_region = true;
                        assert!(swatch.is_none(), "undefined source paint stays unlinked");
                    }
                    blue_link |= *color == blue && swatch.as_deref() == Some("Ink");
                }
            }
        });
        assert!(red_region && blue_link, "valid definitions stay linked and unresolved colors survive");
    }
}

#[test]
fn flattening_regression_freeform_point_coverage_preserves_color_pass() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-freeform-coverage");
    for explicit in [false, true] {
        for opacity in [0.25, 1.0] {
            let src = dir.file(&format!("gradient-{explicit}-{opacity}.vectorcraft"));
            let mut gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
            gradient.gradient.kind = vectorcraft_color::GradientKind::Freeform;
            for stop in &mut gradient.gradient.stops {
                stop.opacity = opacity;
                stop.color = Color::rgb8(200, 30, 30);
            }
            if explicit {
                gradient.freeform = Some(vectorcraft_color::freeform::Freeform {
                    points: vec![vectorcraft_color::freeform::FreeformPoint {
                        at: craft_geom::Point::new(50.0, 25.0),
                        color: Color::rgb8(200, 30, 30),
                        opacity,
                        spread: 1.0,
                        selection_tag: 0,
                    }],
                    ..Default::default()
                });
            }
            strips_source(&src, &[], &[Paint::Gradient(Box::new(gradient))], 1.0);
            for preserve_alpha in [false, true] {
                let mut s = session();
                let id = place(&mut s, &src);
                let region = Rect::new(0.0, 0.0, 400.0, 300.0);
                let before = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, !preserve_alpha);
                let result = s
                    .execute(
                        "object.flattenTransparency",
                        &json!({"ids": [id.0], "preset": "high", "lineArtPpi": 72, "gradientPpi": 72, "preserveAlpha": preserve_alpha}),
                    )
                    .unwrap();
                assert_eq!(result["rasterized"].as_u64().unwrap() > 0, opacity < 1.0, "{result}");
                let after = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, !preserve_alpha);
                for (want, got) in before.pixel(200, 150).into_iter().zip(after.pixel(200, 150)) {
                    assert!(want.abs_diff(got) <= 2, "explicit {explicit}, opacity {opacity}, preserve alpha {preserve_alpha}");
                }
            }
        }
    }
}

#[test]
fn flattening_regression_retained_swatches_include_source_dependencies() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-swatch-dependencies");
    let src = dir.file("tints.vectorcraft");
    let red = Color::rgb8(255, 0, 0);
    let linked = |name: &str| Paint::Solid { color: red, swatch: Some(name.into()), tint: 0.5 };
    let base = vectorcraft_color::Swatch { name: "Base".into(), paint: Paint::solid(red), global: true, spot: true };
    let middle = vectorcraft_color::Swatch { name: "Middle".into(), paint: linked("Base"), global: true, spot: false };
    let tint = vectorcraft_color::Swatch { name: "Tint".into(), paint: linked("Middle"), global: true, spot: false };
    let unused = vectorcraft_color::Swatch { name: "Unused".into(), ..base.clone() };
    for mode in ["missing", "matching", "conflicting", "undefined", "cycle"] {
        let mut defs = vec![tint.clone(), middle.clone(), unused.clone()];
        if mode != "undefined" {
            defs.push(if mode == "cycle" { vectorcraft_color::Swatch { paint: linked("Tint"), ..base.clone() } } else { base.clone() });
        }
        strips_source(&src, &defs, &[linked("Tint")], 1.0);
        let mut s = session();
        let host = match mode {
            "matching" => Some(base.clone()),
            "conflicting" => Some(vectorcraft_color::Swatch { paint: Paint::solid(Color::BLACK), ..base.clone() }),
            _ => None,
        };
        if let Some(host) = &host {
            Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.push(host.clone());
        }
        let id = place(&mut s, &src);
        let over = see_through_rect(&mut s, 240.0);
        s.execute("object.flattenTransparency", &json!({"ids": [id.0, over]})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.swatch("Tint"), Some(&tint), "{mode}");
        let mut expected_middle = middle.clone();
        if matches!(mode, "conflicting" | "undefined") {
            expected_middle.paint.map_links(&mut |_, link, _| {
                *link = None;
                true
            });
        }
        assert_eq!(d.swatch("Middle"), Some(&expected_middle), "{mode}");
        if mode == "cycle" {
            let mut cycle_base = base.clone();
            cycle_base.paint = Paint::Solid { color: red, swatch: None, tint: 1.0 };
            assert_eq!(d.swatch("Base"), Some(&cycle_base));
        } else {
            assert_eq!(d.swatch("Base"), host.as_ref().or(if mode == "undefined" { None } else { Some(&base) }), "{mode}");
        }
        assert!(d.swatch("Unused").is_none());
        assert_eq!(d.swatch_link("Tint"), Some(("Middle".into(), 0.5)));
        if mode == "missing" || mode == "matching" {
            assert!(d.tint_paint("Base", 0.5).is_some(), "the imported base can be reapplied");
        }
        let mut retained = false;
        d.walk(|n| retained |= n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Solid { swatch: Some(name), .. } if name == "Tint")));
        assert!(retained, "the tint remains usable by retained vector art: {mode}");
    }
}

#[test]
fn flattening_regression_eligible_placed_gradients_stay_vector() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Folder::new("flatten-placed-vector-gradient");
    for opacity in [0.25, 1.0] {
        let src = dir.file(&format!("linear-{opacity}.vectorcraft"));
        let gradient = vectorcraft_color::GradientPaint::new(Default::default());
        strips_source(&src, &[], &[Paint::Gradient(Box::new(gradient))], opacity);
        let mut s = session();
        let id = place(&mut s, &src);
        let before = picture(&s);
        let result = s.execute("object.flattenTransparency", &json!({"ids": [id.0], "preset": "high"})).unwrap();
        assert_eq!(result["rasterized"], 0, "{result}");
        assert_eq!(result["vector"].as_u64().unwrap() > 0, opacity < 1.0, "{result}");
        let d = &s.doc().unwrap().doc;
        if opacity < 1.0 {
            let mut retained = false;
            d.walk(|n| retained |= n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Gradient(_))));
            assert!(retained, "eligible gradient remains editable");
        } else {
            assert!(matches!(d.node(id).unwrap().kind, NodeKind::PlacedDocument(_)));
        }
        assert!(changed(&before, &picture(&s)) < 0.005);
    }
}

/// Every 3D effect applies to a placed document in one undo step and draws the solids of its file's
/// art, and Expand Appearance keeps those solids: their faces use the pattern of the file, which joins
/// the document beside its own pattern of the same name.
#[test]
fn three_d_effects_build_the_solids_of_a_placed_document() {
    use vectorcraft_doc::PatternDef;
    use vectorcraft_render::effects;

    let dir = Folder::new("placed-3d-solids");
    let src = dir.file("card.vectorcraft");
    let tile = |side: f64, c: [u8; 3]| {
        let art = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), look(c));
        PatternDef::new("Tile", vec![std::sync::Arc::new(art)])
    };
    let swatch = |name: &str, c: [u8; 3]| vectorcraft_color::Swatch {
        name: name.into(),
        paint: Paint::solid(Color::rgb8(c[0], c[1], c[2])),
        global: true,
        spot: false,
    };
    // The tile of the file also shows its symbol and two of its swatches.
    let mut file = Document::new(100.0, 50.0);
    let mut own = tile(10.0, BLUE);
    for (i, name) in ["Ink", "Own"].into_iter().enumerate() {
        file.swatches.push(swatch(name, BLUE));
        let linked = Paint::Solid { color: Color::rgb8(BLUE[0], BLUE[1], BLUE[2]), swatch: Some(name.into()), tint: 1.0 };
        let square = shapes::rectangle(Rect::new(2.0, 2.0, 4.0, 4.0));
        own.art.push(std::sync::Arc::new(Node::path(NodeId(901 + i as u64), square, Appearance::basic(linked, Paint::None, 0.0))));
    }
    let star = |c: [u8; 3]| vectorcraft_doc::Symbol {
        dynamic: false,
        name: "Star".into(),
        art: std::sync::Arc::new(Node::path(NodeId(905), shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)), look(c))),
    };
    file.symbols.push(star(BLUE));
    let instance = NodeKind::SymbolInstance { symbol: "Star".into(), xf: craft_geom::Affine::IDENTITY };
    own.art.push(std::sync::Arc::new(Node::new(NodeId(906), instance)));
    file.patterns.push(own);
    let id = file.alloc_id();
    let tiled = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tile"), Paint::None, 0.0);
    let layer = file.layers[0].id;
    file.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), tiled)).unwrap();
    write(&src, &vectorcraft_format::save_file(&file));

    for effect in ["threeD.extrude", "threeD.classicExtrude", "threeD.inflate", "threeD.rotate", "threeD.classicRotate", "threeD.revolve"] {
        let mut s = session();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.patterns.push(tile(20.0, RED));
        d.swatches.push(swatch("Ink", RED));
        d.symbols.push(star(RED));
        let id = place(&mut s, &src);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let undo = s.doc().unwrap().history.undo.len();
        s.execute("effect.apply", &json!({"effect": effect, "item": null})).unwrap_or_else(|e| panic!("{effect}: {e}"));
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{effect}");
        let solid = {
            let d = &s.doc().unwrap().doc;
            let n = d.node(id).unwrap();
            effects::revolve_art_in(Some(d), n).or_else(|| effects::solid_art_in(Some(d), n)).unwrap_or_else(|| panic!("{effect} draws a solid"))
        };
        s.execute("effect.expandAppearance", &json!({})).unwrap_or_else(|e| panic!("{effect}: {e}"));
        let d = &s.doc().unwrap().doc;
        let n = d.node(id).unwrap();
        assert!(matches!(n.kind, NodeKind::Group { .. }), "{effect}: {:?}", n.kind);
        let (a, b) = (n.geometric_bounds().unwrap(), solid.geometric_bounds().unwrap());
        for off in [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1] {
            assert!(off.abs() < 1.0, "{effect}: {a:?}, drawn {b:?}");
        }
        let mut tiles = std::collections::BTreeSet::new();
        n.walk(&mut |c| {
            tiles.extend(c.appearance.items.iter().filter_map(|item| match item.paint() {
                Paint::Pattern { pattern, .. } => Some(pattern.clone()),
                _ => None,
            }));
        });
        assert_eq!(tiles.iter().map(String::as_str).collect::<Vec<_>>(), ["Tile 2"], "{effect}");
        let named: Vec<&str> = d.patterns.iter().map(|p| p.name.as_str()).filter(|name| name.contains("Tile")).collect();
        assert_eq!(named, ["Tile", "Tile 2"], "{effect}");
        let used = d.pattern("Tile 2").unwrap();
        assert_eq!(used.tile.width(), 10.0, "{effect}: the pattern of the file");
        // The tile's symbol and swatches join the document too. The document defines Ink differently,
        // so the color of the file keeps its look without that link.
        let paints: Vec<Paint> = used.art.iter().filter_map(|n| n.appearance.items.first()).map(|item| item.paint().clone()).collect();
        let blue = Color::rgb8(BLUE[0], BLUE[1], BLUE[2]);
        let own = Paint::Solid { color: blue, swatch: Some("Own".into()), tint: 1.0 };
        for paint in [&Paint::solid(blue), &own] {
            assert!(paints.contains(paint), "{effect}: {paint:?} in {paints:?}");
        }
        assert!(!paints.iter().any(|p| matches!(p, Paint::Solid { swatch: Some(name), .. } if name != "Own")), "{effect}: {paints:?}");
        let shown: Vec<&str> = used
            .art
            .iter()
            .filter_map(|n| if let NodeKind::SymbolInstance { symbol, .. } = &n.kind { Some(symbol.as_str()) } else { None })
            .collect();
        assert_eq!(shown, ["Star 2"], "{effect}");
        let star = &d.symbols.iter().find(|s| s.name == "Star 2").unwrap().art;
        assert_eq!(star.appearance.items[0].paint(), &Paint::solid(blue), "{effect}: the symbol of the file");
        assert_eq!(d.swatch("Own").unwrap().paint, Paint::solid(blue), "{effect}");
        let names = d.patterns.iter().map(|p| &p.name).chain(d.symbols.iter().map(|s| &s.name)).chain(d.swatches_iter().map(|w| &w.name));
        let mounted: Vec<_> = names.filter(|name| name.starts_with("placed:")).collect();
        assert!(mounted.is_empty(), "{effect}: {mounted:?}");
    }
}

/// `d` gets pattern `name`, a square tile of `side` crossed by a line with brush `brush`.
fn brushed_tile(d: &mut Document, name: &str, side: f64, brush: Option<&str>) {
    let mut stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    stroked.stroke_mut().unwrap().brush = brush.map(str::to_owned);
    let square = Node::path(NodeId(910), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), look(BLUE));
    let line = Node::path(NodeId(911), shapes::line((1.0, side / 2.0).into(), (side - 1.0, side / 2.0).into()), stroked);
    let mut tile = vectorcraft_doc::PatternDef::new(name, vec![std::sync::Arc::new(square)]);
    tile.art.push(std::sync::Arc::new(line));
    d.patterns.push(tile);
}

/// `d` gets a 100×50 rectangle painted with pattern `name`.
fn tiled_card(d: &mut Document, name: &str) {
    let tiled = Appearance::basic(vectorcraft_doc::pattern::pattern_paint(name), Paint::None, 0.0);
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    d.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), tiled)).unwrap();
}

/// Expand Appearance of a 3D effect on a placed document brings in the brushes that the tiles of its
/// file, and of a file placed in that one, are stroked with, in the same undo step. Each of the three
/// documents has a different brush `Ribbon`: every tile keeps its own, whose art keeps the pattern and
/// the swatch of its file.
#[test]
fn expanding_a_placed_documents_solids_keeps_the_brushes_of_its_file() {
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Calligraphic, Scatter};

    let ribbon = |kind: BrushKind| Brush { name: "Ribbon".into(), kind };
    let round = |size: f64| ribbon(BrushKind::Calligraphic(Calligraphic { size, ..Default::default() }));
    let dir = Folder::new("placed-3d-brushes");
    let (inner, outer) = (dir.file("inner.vectorcraft"), dir.file("outer.vectorcraft"));
    let mut d = Document::new(100.0, 50.0);
    vectorcraft_brush::store(&mut d, &[round(5.0)]);
    brushed_tile(&mut d, "Tile", 12.0, Some("Ribbon"));
    tiled_card(&mut d, "Tile");
    write(&inner, &vectorcraft_format::save_file(&d));

    let blue = Paint::solid(Color::rgb8(BLUE[0], BLUE[1], BLUE[2]));
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.swatches.push(vectorcraft_color::Swatch { name: "Own".into(), paint: blue.clone(), global: true, spot: false });
    brushed_tile(d, "Dots", 4.0, None);
    let linked = Paint::Solid { color: Color::rgb8(BLUE[0], BLUE[1], BLUE[2]), swatch: Some("Own".into()), tint: 1.0 };
    let square = |id: u64, x: f64, paint: Paint| {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 2.0, 2.0)), Appearance::basic(paint, Paint::None, 0.0)))
    };
    let art = Node::group(NodeId(920), vec![square(921, 0.0, linked.clone()), square(922, 2.0, vectorcraft_doc::pattern::pattern_paint("Dots"))]);
    vectorcraft_brush::store(d, &[ribbon(BrushKind::Scatter(Scatter { art, ..Default::default() }))]);
    brushed_tile(d, "Tile", 10.0, Some("Ribbon"));
    tiled_card(d, "Tile");
    place(&mut s, &inner);
    save(&mut s, &outer);

    let mut s = session();
    let id = place(&mut s, &outer);
    vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &[round(48.0)]);
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "threeD.extrude", "item": null})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);

    let d = &s.doc().unwrap().doc;
    let mut tiles = std::collections::BTreeSet::new();
    d.node(id).unwrap().walk(&mut |n| {
        tiles.extend(n.appearance.items.iter().filter_map(|item| match item.paint() {
            Paint::Pattern { pattern, .. } => Some(pattern.clone()),
            _ => None,
        }));
    });
    // The brush of the line in the tile that is `side` wide.
    let brush_of = |side: f64| {
        let tile = tiles.iter().filter_map(|name| d.pattern(name)).find(|p| p.tile.width() == side).unwrap_or_else(|| panic!("{side}: {tiles:?}"));
        let line = tile.art.iter().find_map(|n| n.appearance.stroke()?.brush.clone()).unwrap();
        vectorcraft_brush::find(d, &line).unwrap_or_else(|| panic!("{line} is in the document"))
    };
    assert_eq!(brush_of(12.0).kind, round(5.0).kind, "the tile of the inner file");
    let BrushKind::Scatter(scatter) = brush_of(10.0).kind else { panic!("the tile of the outer file") };
    let mut paints = vec![];
    scatter.art.walk(&mut |n| paints.extend(n.appearance.items.iter().map(|item| item.paint().clone())));
    assert!(paints.contains(&linked), "{paints:?}");
    assert_eq!(d.swatch("Own").unwrap().paint, blue);
    let dots = paints.iter().find_map(|p| if let Paint::Pattern { pattern, .. } = p { d.pattern(pattern) } else { None });
    assert_eq!(dots.unwrap().tile.width(), 4.0, "the pattern that the brush draws with");
    let library = vectorcraft_brush::library(d);
    assert_eq!(library.len(), 3, "{library:?}");
    assert_eq!(library[0], round(48.0), "the document keeps its own brush");
    assert!(library.iter().all(|b| b.name.starts_with("Ribbon")), "{library:?}");

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(vectorcraft_brush::library(&s.doc().unwrap().doc), [round(48.0)]);
}

/// Expand Appearance of a 3D effect on a placed document leaves the brush library alone when what the
/// faces use has no brush, also when a pattern of the file that they don't use has one.
#[test]
fn expanding_a_placed_documents_solids_brings_in_no_unused_brush() {
    let dir = Folder::new("placed-3d-unused-brush");
    let src = dir.file("card.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    vectorcraft_brush::store(&mut d, &[nib(8.0)]);
    brushed_tile(&mut d, "Spare", 12.0, Some("Nib"));
    brushed_tile(&mut d, "Tile", 10.0, None);
    tiled_card(&mut d, "Tile");
    write(&src, &vectorcraft_format::save_file(&d));

    let mut s = session();
    let id = place(&mut s, &src);
    let library = |s: &Session| s.doc().unwrap().doc.unknown.get(vectorcraft_brush::DOC_KEY).cloned();
    let before = library(&s);
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "threeD.extrude", "item": null})).unwrap();
    s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
    assert!(s.doc().unwrap().doc.pattern("Tile").is_some(), "the tile of the faces joined the document");
    assert_eq!(library(&s), before);
}

/// Each copy that a Transform effect makes of a placed document's solids carries the shadow listed
/// before it, and Expand Appearance brings the pattern and the brush that the faces of the copies use
/// into the document under the names they have in the file, in one undo step.
#[test]
fn expanding_copied_solids_of_a_placed_document_keeps_the_patterns_of_its_file() {
    let dir = Folder::new("placed-3d-copied-solids");
    let src = dir.file("card.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    vectorcraft_brush::store(&mut d, &[nib(8.0)]);
    brushed_tile(&mut d, "Tile", 10.0, Some("Nib"));
    tiled_card(&mut d, "Tile");
    write(&src, &vectorcraft_format::save_file(&d));

    let mut s = session();
    let id = place(&mut s, &src);
    for (effect, params) in [
        ("threeD.extrude", json!({"depth": 10, "rotationX": 0, "rotationY": 0, "rotationZ": 0})),
        ("stylize.dropShadow", json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"})),
        ("distort.transform", json!({"moveH": 150, "copies": 1})),
    ] {
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": effect, "params": params, "item": null})).unwrap();
    }
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);

    let d = &s.doc().unwrap().doc;
    let mut tiled = vec![];
    let mut effects = 0;
    d.node(id).unwrap().walk(&mut |n| {
        effects += n.appearance.effects.len();
        tiled.extend(n.appearance.items.iter().filter_map(|item| match item.paint() {
            Paint::Pattern { pattern, .. } => Some(pattern.clone()),
            _ => None,
        }));
    });
    assert!(tiled.len() >= 2 && tiled.iter().all(|name| name == "Tile"), "a face of each copy has the tile: {tiled:?}");
    assert_eq!(effects, 0, "no effects are left");
    assert_eq!(d.pattern("Tile").unwrap().tile.width(), 10.0, "the pattern of the file");
    assert!(vectorcraft_brush::find(d, "Nib").is_some(), "the brush of the tile joined the document");
}

/// The Transform effect of a group reshapes the solids of a placed document in it, and Expand
/// Appearance of the group brings the pattern and the brush that their faces use into the document
/// under the names they have in the file, in one undo step. A shadow of the group before the
/// Transform, which each copy carries, does not change that. Another object in the group stays on its
/// perspective plane.
#[test]
fn expanding_a_group_keeps_the_patterns_of_a_placed_documents_solids_in_it() {
    let dir = Folder::new("placed-3d-in-a-group");
    let src = dir.file("card.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    vectorcraft_brush::store(&mut d, &[nib(8.0)]);
    brushed_tile(&mut d, "Tile", 10.0, Some("Nib"));
    tiled_card(&mut d, "Tile");
    write(&src, &vectorcraft_format::save_file(&d));

    for shadow in [false, true] {
        let mut s = session();
        let id = place(&mut s, &src);
        let solid = json!({"depth": 10, "rotationX": 0, "rotationY": 0, "rotationZ": 0});
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "threeD.extrude", "params": solid, "item": null})).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let (flat, layer) = (doc.alloc_id(), doc.layers[0].id);
        let mut beside = Node::path(flat, shapes::rectangle(Rect::new(0.0, 100.0, 40.0, 140.0)), look(BLUE));
        let plane = vectorcraft_doc::PerspectiveAttachment { plane: "right".into(), ..Default::default() };
        beside.extras_mut().perspective = Some(Box::new(plane.clone()));
        doc.insert(Some(layer), 0, beside).unwrap();
        let group = s.execute("object.group", &json!({"ids": [id.0, flat.0]})).unwrap()["id"].as_u64().unwrap();
        if shadow {
            let params = json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
            s.execute("effect.apply", &json!({"ids": [group], "effect": "stylize.dropShadow", "params": params, "item": null})).unwrap();
        }
        let copies = json!({"moveH": 150, "copies": 1});
        s.execute("effect.apply", &json!({"ids": [group], "effect": "distort.transform", "params": copies, "item": null})).unwrap();
        let undo = s.doc().unwrap().history.undo.len();
        s.execute("effect.expandAppearance", &json!({"ids": [group]})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "shadow: {shadow}");

        let d = &s.doc().unwrap().doc;
        let mut tiled = vec![];
        let mut effects = 0;
        let mut on_plane = 0;
        d.node(NodeId(group)).unwrap().walk(&mut |n| {
            effects += n.appearance.effects.len();
            on_plane += usize::from(n.extras().perspective.as_deref() == Some(&plane));
            tiled.extend(n.appearance.items.iter().filter_map(|item| match item.paint() {
                Paint::Pattern { pattern, .. } => Some(pattern.clone()),
                _ => None,
            }));
        });
        assert!(tiled.len() >= 2 && tiled.iter().all(|name| name == "Tile"), "a face of each copy has the tile, shadow {shadow}: {tiled:?}");
        assert!(on_plane > 0, "the other object stays on its plane, shadow {shadow}");
        assert_eq!(effects, 0, "no effects are left, shadow {shadow}");
        assert_eq!(d.pattern("Tile").unwrap().tile.width(), 10.0, "the pattern of the file, shadow {shadow}");
        assert!(vectorcraft_brush::find(d, "Nib").is_some(), "the brush of the tile joined the document, shadow {shadow}");
    }
}

/// Expand Appearance of a Transform effect on a placed document, or on a group that holds one, brings the
/// pattern that the file's art is painted with into the document, also when the document has another
/// pattern of that name. So does a group's Transform whose copies each carry a shadow. The art looks as
/// before, and the command is one undo step.
#[test]
fn expanding_a_moved_placed_document_keeps_the_patterns_of_its_file() {
    let dir = Folder::new("placed-moved-patterns");
    let src = dir.file("card.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    brushed_tile(&mut d, "Tile", 10.0, None);
    tiled_card(&mut d, "Tile");
    write(&src, &vectorcraft_format::save_file(&d));

    for (grouped, shadow) in [(false, false), (true, false), (true, true)] {
        let case = format!("grouped: {grouped}, shadow: {shadow}");
        let mut s = session();
        let placed = place(&mut s, &src);
        brushed_tile(std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc), "Tile", 4.0, None);
        let id = if grouped { NodeId(s.execute("object.group", &json!({"ids": [placed.0]})).unwrap()["id"].as_u64().unwrap()) } else { placed };
        if shadow {
            let params = json!({"x": 20, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
            s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": params, "item": null})).unwrap();
        }
        let params = json!({"moveV": 60, "copies": 1});
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": params, "item": null})).unwrap();
        let before = picture(&s);
        let undo = s.doc().unwrap().history.undo.len();
        s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{case}");

        let d = &s.doc().unwrap().doc;
        let mut tiles = vec![];
        d.node(id).unwrap().walk(&mut |n| {
            tiles.extend(n.appearance.items.iter().filter_map(|item| match item.paint() {
                Paint::Pattern { pattern, .. } => Some(d.pattern(pattern).map(|p| p.tile.width())),
                _ => None,
            }));
        });
        assert_eq!(tiles, [Some(10.0); 2], "{case}: the original and its copy have the tile of the file");
        assert_eq!(d.pattern("Tile").unwrap().tile.width(), 4.0, "{case}: the document keeps its own pattern");
        let share = changed(&before, &picture(&s));
        assert!(share < 0.005, "{case}: {share} of the picture changed");
    }
}

/// Expand Appearance and Expand of a Transform effect on a placed document warn when a blend in the pattern
/// that joins the document stays live because of its color adjustment, so that the random Transform effects
/// of its keys take new values. A blend without an adjustment becomes a group with the values it has.
#[test]
fn expanding_a_placed_document_tells_that_a_blend_in_its_pattern_takes_new_random_values() {
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect};

    let dir = Folder::new("placed-random-blend-tile");
    let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    for adjusted in [true, false] {
        let src = dir.file(&format!("card-{adjusted}.vectorcraft"));
        let key = |id: u64, x: f64| {
            let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 2.0, x + 2.0, 4.0)), look(RED));
            n.appearance.effects.push(effect("distort.transform", json!({"moveH": 3, "random": true})));
            Arc::new(n)
        };
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let mut blend = Node::new(NodeId(922), NodeKind::Blend { children: vec![key(920, 1.0), key(921, 9.0)], spec: Box::new(spec) });
        if adjusted {
            blend.appearance.effects.push(effect("adjust.hueSaturation", json!({"hue": 120})));
        }
        let mut d = Document::new(100.0, 50.0);
        brushed_tile(&mut d, "Tile", 20.0, None);
        d.patterns[0].art.push(Arc::new(blend));
        d.raise_next_id(923);
        tiled_card(&mut d, "Tile");
        write(&src, &vectorcraft_format::save_file(&d));

        for command in ["effect.expandAppearance", "object.expand"] {
            let mut s = session();
            let id = place(&mut s, &src);
            let params = json!({"moveV": 60, "copies": 1});
            s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": params, "item": null})).unwrap();
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            let params = if command == "object.expand" { json!({"object": true, "fill": false, "stroke": false}) } else { json!({"ids": [id.0]}) };
            let reply = s.execute(command, &params).unwrap();
            let given = reply["warningDetails"].as_array().into_iter().flatten();
            let given = given.filter(|w| *w == vectorcraft_flatten::placed::RANDOM_BLEND_REFUSED).count();
            assert_eq!(given, usize::from(adjusted), "{command}, adjusted {adjusted}: {reply}");
            let blends = s.doc().unwrap().doc.pattern("Tile").unwrap().art.iter().filter(|n| matches!(n.kind, NodeKind::Blend { .. })).count();
            assert_eq!(blends, usize::from(adjusted), "{command}, adjusted {adjusted}: the blend in the tile");
        }
    }
}

#[test]
fn print_preflight_leaves_saved_placed_preview_resolution_unchecked() {
    let dir = Folder::new("print-preflight-placed-preview-resolution");
    let card = dir.file("card.vectorcraft");
    let photo = dir.file("photo.png");
    let job = dir.file("job.vectorcraft");
    star_source(&card, "resolution of a missing placement");
    write(&photo, &crate::tests_links::png(600, 300, RED));

    let mut s = session();
    let id = place(&mut s, &card);
    let raster = crate::tests_links::place(&mut s, &photo);
    save(&mut s, &job);
    std::fs::remove_file(&card).unwrap();
    open(&mut s, &job);

    let low = s.execute("document.preflight", &json!({"output": "print", "minPpi": 1})).unwrap();
    let high = s.execute("document.preflight", &json!({"output": "print", "minPpi": 9600})).unwrap();
    let resolution = |v: &Value| v["checks"].as_array().unwrap().iter().find(|c| c["kind"] == "resolution").unwrap().clone();
    assert_eq!(resolution(&low)["status"], "notChecked", "{low}");
    for v in [&low, &high] {
        assert_eq!(resolution(v)["notChecked"], 1, "{v}");
        assert!(v["outputWarnings"].to_string().contains("placed document output as its preview"));
        assert!(v["findings"].as_array().unwrap().iter().any(|f| f["code"] == "missingLink" && f["ids"] == json!([id.0])));
    }
    let low_res = high["findings"].as_array().unwrap().iter().filter(|f| f["code"] == "lowResolution").collect::<Vec<_>>();
    assert_eq!(low_res.len(), 1, "{high}");
    assert_eq!(low_res[0]["ids"], json!([raster.0]));
}
