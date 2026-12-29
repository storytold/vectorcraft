//! Drawings whose entities are read again in batches come in as those read at once, within the room
//! the read has, and a read reports how far it is and stops when it is canceled.

use std::cell::RefCell;
use std::rc::Rc;
#[cfg(not(target_family = "wasm"))]
use std::sync::Arc;

use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
#[cfg(not(target_family = "wasm"))]
use vectorcraft_doc::source::{OpenFile, SPARE_MEMORY, SourceError, with_free};

#[cfg(not(target_family = "wasm"))]
use super::entity::MANY_ARRAYS;
#[cfg(not(target_family = "wasm"))]
use super::mline::NO_ROOM_FOR_NAMES;
#[cfg(not(target_family = "wasm"))]
use super::parts::{CHUNK_MEMORY, Size};
use super::*;
#[cfg(not(target_family = "wasm"))]
use crate::dwg::NO_MEMORY;

/// Every entity in a batch of its own, and none kept in memory.
pub(super) const NO_ROOM: Room = Room { batch_bytes: 1, batches: 0, tags: 1 << 20, bytes: 1 << 30, chunk_bytes: 64 << 20 };

/// What `bytes` comes in as with `o`, after checking that it comes in the same in batches.
pub(super) fn alike(bytes: &[u8], o: &ImportOptions) -> Imported {
    let none = Xrefs::none();
    let whole = import(bytes, o).unwrap();
    // The second one keeps some batches before it finds that there are more.
    for room in [NO_ROOM, Room { batches: 1, ..NO_ROOM }] {
        let (parts, _) = import_impl(Source::Borrowed(bytes), o, &none, false, room).unwrap();
        assert_eq!(serde_json::to_value(&parts.document).unwrap(), serde_json::to_value(&whole.document).unwrap());
        assert_eq!(parts.warnings, whole.warnings);
    }
    whole
}

/// A DXF file of `sections`, each its name and its `(code, value)` pairs.
fn file(sections: &[(&str, &[(i32, &str)])]) -> Vec<u8> {
    let mut s = String::new();
    for (name, tags) in sections {
        s.push_str(&format!("  0\nSECTION\n  2\n{name}\n"));
        for (code, value) in *tags {
            s.push_str(&format!("{code:>3}\n{value}\n"));
        }
        s.push_str("  0\nENDSEC\n");
    }
    s.push_str("  0\nEOF\n");
    s.into_bytes()
}

const LINE: [(i32, &str); 6] = [(0, "LINE"), (8, "Walls"), (10, "0"), (20, "0"), (11, "90"), (21, "40")];

/// `n` lines.
fn lines(n: usize) -> Vec<u8> {
    file(&[("ENTITIES", &LINE.repeat(n))])
}

/// Two blocks, inserts with attributes, a polyline with its vertices, and lines in model and paper space.
fn mixed() -> Vec<u8> {
    let block = |name| [(0, "BLOCK"), (8, "0"), (2, name), (70, "0"), (10, "0"), (20, "0")];
    let mut blocks = vec![];
    for name in ["Door", "Window"] {
        blocks.extend(block(name));
        blocks.extend(LINE);
        blocks.push((0, "ENDBLK"));
    }
    let mut entities = LINE.to_vec();
    for name in ["Window", "Door"] {
        entities.extend([(0, "INSERT"), (8, "0"), (66, "1"), (2, name), (10, "20"), (20, "30")]);
        entities.extend([(0, "ATTRIB"), (8, "0"), (10, "20"), (20, "30"), (40, "5"), (1, "A1"), (2, "TAG"), (70, "0"), (0, "SEQEND")]);
    }
    entities.extend([(0, "POLYLINE"), (8, "Roof"), (66, "1"), (70, "1")]);
    for (x, y) in [("0", "0"), ("50", "0"), ("25", "60")] {
        entities.extend([(0, "VERTEX"), (8, "Roof"), (10, x), (20, y)]);
    }
    entities.push((0, "SEQEND"));
    entities.extend(LINE);
    entities.extend([(0, "CIRCLE"), (67, "1"), (8, "Title"), (10, "5"), (20, "5"), (40, "4")]);
    file(&[("BLOCKS", &blocks), ("ENTITIES", &entities)])
}

#[test]
fn entities_read_in_batches_come_in_as_they_do_at_once() {
    let bytes = mixed();
    let read = |room| Parts::read(Source::Borrowed(&bytes), room, Want::Art).unwrap();
    assert!(read(NO_ROOM).not_held().is_some() && read(Room::default()).not_held().is_none());
    let model = alike(&bytes, &ImportOptions::default());
    let names: Vec<&str> = model.document.layers.iter().filter_map(|l| l.name.as_deref()).collect();
    assert_eq!(names, ["Walls", "0", "Roof"]);
    // The only thing that says there is a paper layout is the circle, which is in the last batch.
    let paper = alike(&bytes, &ImportOptions { layout: Some("Layout1".into()), ..ImportOptions::default() });
    let names: Vec<&str> = paper.document.layers.iter().filter_map(|l| l.name.as_deref()).collect();
    assert_eq!(names, ["Title"]);
}

#[test]
fn a_drawing_read_in_batches_is_fitted_when_its_scale_is_refused() {
    let o = ImportOptions { unit: Some(Unit::Inches), scale: Some(1e-6), ..ImportOptions::default() };
    let bytes = lines(3);
    let read = |room| import_impl(Source::Borrowed(&bytes), &o, &Xrefs::none(), true, room).unwrap();
    let ((parts, refused), (whole, why)) = (read(NO_ROOM), read(Room::default()));
    assert!(why.is_some());
    assert_eq!(refused, why);
    assert_eq!(serde_json::to_value(&parts.document).unwrap(), serde_json::to_value(&whole.document).unwrap());
    assert_eq!(import_impl(Source::Borrowed(&bytes), &o, &Xrefs::none(), false, NO_ROOM).err(), why);
}

#[test]
fn the_layouts_of_a_drawing_are_read_without_its_entities() {
    let bytes = mixed();
    let parts = Parts::read(Source::Borrowed(&bytes), NO_ROOM, Want::Info).unwrap();
    assert!(parts.not_held().is_some());
    let names: Vec<String> = reader::Drawing::read(parts.document()).layouts.into_iter().map(|l| l.name).collect();
    assert_eq!(names, ["Model", "Layout1"]);
}

/// Not in the web app, where the room is all there is whatever memory is free.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_drawing_past_its_room_in_memory_is_read_again_or_refused() {
    let bytes = lines(20);
    // Each line is a batch of nine group codes: some of them fit, not all.
    let room = Room { batch_bytes: 1, batches: usize::MAX, tags: 40, ..Room::default() };
    // Leaders stay in memory for the texts they point to.
    let leader = [(0, "LEADER"), (8, "0"), (340, "B7"), (10, "0"), (20, "0"), (10, "9"), (20, "9")];
    let leaders = file(&[("ENTITIES", &leader.repeat(20))]);
    let read_with = |bytes: &[u8], free, room| {
        with_free(Some(free), None, || Parts::read(Source::Borrowed(bytes), room, Want::Art).map(|parts| parts.not_held().is_some()))
    };
    let read = |bytes, room| read_with(bytes, 0, room);
    assert_eq!(read(&bytes, room), Ok(true));
    let refused = Err(NO_MEMORY.to_string());
    assert_eq!(read(&leaders, room), refused);
    // Without a figure for the free memory, the room is all there is.
    let unknown = Parts::read(Source::Borrowed(&leaders), room, Want::Art).err();
    assert_eq!(unknown.as_deref(), Some("the drawing is too large to open"));
    // Past its room, the free memory decides.
    let enough = CHUNK_MEMORY + SPARE_MEMORY;
    assert_eq!(read_with(&leaders, enough, room), Ok(true));
    assert_eq!(read_with(&leaders, enough - 1, room), refused);
    assert_eq!(read(&bytes, Room { tags: 1 << 10, ..room }), Ok(false));
    // One object is past the reader's own limit for a part, whatever memory is free.
    assert_eq!(read_with(&bytes, u64::MAX, Room { tags: 5, ..room }), Err("the drawing is too large to open".to_string()));
    // The memory they take counts too.
    let of_lines = Size::of(&craft_dxf::parse(&bytes).unwrap()).bytes;
    let room = Room { tags: 1 << 10, ..room };
    assert_eq!(read(&bytes, Room { bytes: of_lines / 2, ..room }), Ok(true));
    assert_eq!(read(&bytes, Room { bytes: 10, ..room }), refused);
}

/// A referenced drawing on disk whose entities are read in batches comes in as it does from memory: its
/// blocks, and only the entities of its model space.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_reference_read_in_batches_comes_in_as_it_does_at_once() {
    let block = |name, flags, path| [(0, "BLOCK"), (8, "0"), (2, name), (70, flags), (10, "0"), (20, "0"), (3, name), (1, path), (0, "ENDBLK")];
    let insert = |name| [(0, "INSERT"), (8, "0"), (2, name), (10, "10"), (20, "20")];
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("plan.dxf"), mixed()).unwrap();
    let host = file(&[("BLOCKS", &block("Plan", "4", "plan.dxf")), ("ENTITIES", &insert("Plan"))]);
    let read = |stored: &str, _: Option<&str>, max: u64| {
        let path = dir.path().join(stored);
        let disk = OpenFile::open(&path).unwrap();
        assert!(disk.len() <= max);
        XrefFile::Read { path: path.to_string_lossy().into_owned(), file: XrefData::Disk(Arc::new(disk)) }
    };
    let from_disk = Xrefs { read: &read, ..Xrefs::none() };
    let bytes = mixed();
    let in_memory = |stored: &str, _: Option<&str>, _: u64| XrefFile::in_memory(dir.path().join(stored).to_string_lossy(), bytes.clone());
    let from_memory = Xrefs { read: &in_memory, ..Xrefs::none() };
    let import = |xrefs: &Xrefs<'_>, room| import_impl(Source::Borrowed(&host), &ImportOptions::default(), xrefs, false, room).unwrap().0;
    let whole = import(&from_memory, Room::default());
    let names: Vec<&str> = whole.document.symbols.iter().map(|s| s.name.as_str()).collect();
    assert!(["Plan", "Plan|Door", "Plan|Window"].iter().all(|name| names.contains(name)), "{names:?}");
    for (xrefs, room) in [(&from_disk, NO_ROOM), (&from_memory, NO_ROOM), (&from_disk, Room::default())] {
        let read = import(xrefs, room);
        assert_eq!(serde_json::to_value(&read.document).unwrap(), serde_json::to_value(&whole.document).unwrap());
        assert_eq!((read.warnings, read.read_xrefs), (whole.warnings.clone(), whole.read_xrefs.clone()));
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn an_owned_file_changed_by_a_batch_callback_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plan.dxf");
    std::fs::write(&path, lines(3)).unwrap();
    let file = OpenFile::open(&path).unwrap();
    let parts = Parts::read_owned(XrefData::Disk(Arc::new(file)), NO_ROOM).unwrap();
    let mut changed = false;
    let result = parts.each_batch(|_| {
        if !changed {
            std::fs::write(&path, lines(5)).unwrap();
            changed = true;
        }
        Ok(())
    });
    assert!(changed);
    assert_eq!(result.unwrap_err(), SourceError::Changed.to_string());
}

/// A block that keeps no more of a referenced drawing's entities has the ones so far. When the file changed by
/// then, that is an error all the same.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_reference_that_changed_is_an_error_also_when_the_rest_is_not_kept() {
    let block = [(0, "BLOCK"), (8, "0"), (2, "Plan"), (70, "0"), (10, "0"), (20, "0"), (0, "ENDBLK")];
    let host = file(&[("BLOCKS", &block), ("ENTITIES", &LINE)]);
    let read = |changes: bool| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plan.dxf");
        std::fs::write(&path, lines(3)).unwrap();
        let open = OpenFile::open(&path).unwrap();
        let parts = Parts::read_owned(XrefData::Disk(Arc::new(open)), NO_ROOM).unwrap();
        let tags = craft_dxf::parse(&host).unwrap();
        let mut d = reader::Drawing::read(craft_dxf::model::Document::read(&tags));
        let mut def = d.blocks.remove("PLAN").unwrap();
        def.batches = Some(&parts);
        let mut seen = 0;
        let mut conv = entity::Converter::new(d.refs.clone(), Default::default(), Default::default());
        let items = conv.block_items("Plan", &def, |_, _| {
            seen += 1;
            if changes && seen == 2 {
                std::fs::write(&path, lines(5)).unwrap();
            }
            seen < 2
        });
        (items.map(|items| items.len()), seen)
    };
    assert_eq!(read(false), (Ok(1), 2));
    assert_eq!(read(true), (Err(SourceError::Changed.to_string()), 2));
}

/// A referenced drawing whose file changes before all its entities are read ends the import with an error
/// that names it, and one that changes while it is first read is left out.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_reference_that_changes_while_it_is_read_is_not_mixed_with_the_old_one() {
    let block = |name, path| [(0, "BLOCK"), (8, "0"), (2, name), (70, "4"), (10, "0"), (20, "0"), (3, name), (1, path), (0, "ENDBLK")];
    let insert = |name| [(0, "INSERT"), (8, "0"), (2, name), (10, "10"), (20, "20")];
    let host = file(&[("BLOCKS", &[block("A", "a.dxf"), block("B", "b.dxf")].concat()), ("ENTITIES", &[insert("A"), insert("B")].concat())]);
    // `a.dxf` changes when `on` is looked for or, for itself, between its opening and its reading.
    let import = |on: &str| {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.dxf", "b.dxf"] {
            std::fs::write(dir.path().join(name), lines(3)).unwrap();
        }
        let read = |stored: &str, _: Option<&str>, _: u64| {
            let file = Arc::new(OpenFile::open(&dir.path().join(stored)).unwrap());
            if stored == on {
                std::fs::write(dir.path().join("a.dxf"), lines(5)).unwrap();
            }
            XrefFile::Read { path: stored.into(), file: XrefData::Disk(file) }
        };
        let xrefs = Xrefs { read: &read, ..Xrefs::none() };
        import_impl(Source::Borrowed(&host), &ImportOptions::default(), &xrefs, false, NO_ROOM).map(|(r, _)| r)
    };
    let changed = SourceError::Changed.to_string();
    let first = import("a.dxf").unwrap();
    assert_eq!(first.missing_xrefs, [Xref { name: "A".into(), path: "a.dxf".into() }]);
    assert!(first.warnings.iter().any(|w| w.contains("`A`") && w.contains(&changed)), "{:?}", first.warnings);
    let why = import("b.dxf").unwrap_err();
    assert!(why.contains("`A`") && why.contains(&changed), "{why}");
}

/// Text past what an import keeps still counts for where the drawing lands.
#[test]
fn art_left_out_of_a_drawing_read_in_batches_still_places_it() {
    let long = "x".repeat(50 << 10);
    let text = |y| [(0, "TEXT"), (8, "0"), (10, "0"), (20, y), (40, "5"), (1, long.as_str())];
    let r = alike(&file(&[("ENTITIES", &["0", "100", "200", "900"].map(text).concat())]), &ImportOptions::default());
    assert!(r.warnings.iter().any(|w| w.contains("64 MB of text")), "{:?}", r.warnings);
}

/// An insert whose attributes have more text than is left is drawn without them.
#[test]
fn an_insert_with_too_much_text_is_kept_without_it_in_batches() {
    // The first text leaves no room for the attribute when the drawing is drawn, and both leave none
    // when its items are kept.
    let (long, tag) = ("x".repeat(60 << 10), "x".repeat(10 << 10));
    let text = [(0, "TEXT"), (8, "0"), (10, "0"), (20, "0"), (40, "5"), (1, long.as_str())];
    let mut blocks = vec![(0, "BLOCK"), (8, "0"), (2, "*U1"), (70, "1"), (10, "0"), (20, "0")];
    blocks.extend(LINE);
    blocks.push((0, "ENDBLK"));
    let mut entities = text.repeat(2);
    entities.extend([(0, "INSERT"), (8, "0"), (66, "1"), (2, "*U1"), (10, "20"), (20, "30")]);
    entities.extend([(0, "ATTRIB"), (8, "0"), (10, "20"), (20, "30"), (40, "5"), (1, tag.as_str()), (2, "TAG"), (70, "0"), (0, "SEQEND")]);
    let r = alike(&file(&[("BLOCKS", &blocks), ("ENTITIES", &entities)]), &ImportOptions::default());
    assert!(r.warnings.iter().any(|w| w.contains("64 MB of text")), "{:?}", r.warnings);
    // One of the two texts, and the block.
    let shown: Vec<_> = r.document.layers.iter().map(|layer| layer.children().map_or(0, |art| art.len())).collect();
    assert_eq!(shown.iter().sum::<usize>(), 2, "{shown:?}");
}

/// The leaders and regions of a drawing don't count for what `document.dxfInfo` reads of it.
#[cfg(not(target_family = "wasm"))]
#[test]
fn the_layouts_of_a_drawing_of_many_leaders_are_read_in_little_room() {
    let leader = [(0, "LEADER"), (8, "0"), (340, "B7"), (10, "0"), (20, "0"), (10, "9"), (20, "9")];
    let bytes = file(&[("ENTITIES", &leader.repeat(20))]);
    let room = Room { tags: 40, ..NO_ROOM };
    let read = |want| with_free(Some(0), None, || Parts::read(Source::Borrowed(&bytes), room, want).err());
    assert_eq!((read(Want::Info), read(Want::Art).as_deref()), (None, Some(NO_MEMORY)));
}

/// Text past what one chunk may hold is kept when the drawing has more chunks, while there is memory.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_drawing_of_many_chunks_has_the_limits_of_one_for_each() {
    let long = "x".repeat(50 << 10);
    let text = |y| [(0, "TEXT"), (8, "0"), (10, "0"), (20, y), (40, "5"), (1, long.as_str())];
    let bytes = file(&[("ENTITIES", &["0", "100", "200", "900"].map(text).concat())]);
    let read = |chunk_bytes, free| {
        let room = Room { chunk_bytes, ..NO_ROOM };
        with_free(Some(free), None, || import_impl(Source::Borrowed(&bytes), &ImportOptions::default(), &Xrefs::none(), false, room))
    };
    let cut = |r: &Imported| r.warnings.iter().any(|w| w.contains("64 MB of text"));
    let one = read(64 << 20, 0).unwrap().0;
    assert!(cut(&one), "{:?}", one.warnings);
    let many = read(50 << 10, u64::MAX).unwrap().0;
    assert!(!cut(&many), "{:?}", many.warnings);
    let kept = |r: &Imported| r.document.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum::<usize>();
    assert_eq!((kept(&one) < 4, kept(&many)), (true, 4));
    // Without free memory for more, it opens as a drawing of one chunk does.
    let short = read(50 << 10, 0).unwrap().0;
    assert_eq!((kept(&short), &short.warnings), (kept(&one), &one.warnings));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn blocks_and_layout_items_share_the_memory_budget() {
    let long = "x".repeat(24 << 10);
    let note = [(0, "TEXT"), (8, "0"), (10, "0"), (20, "0"), (40, "5"), (1, long.as_str())];
    let mut blocks = vec![];
    let mut entities = note.to_vec();
    for name in ["A", "B"] {
        blocks.extend([(0, "BLOCK"), (8, "0"), (2, name), (70, "0"), (10, "0"), (20, "0")]);
        blocks.extend(note);
        blocks.push((0, "ENDBLK"));
        entities.extend([(0, "INSERT"), (8, "0"), (2, name), (10, "20"), (20, "30")]);
    }
    let bytes = file(&[("BLOCKS", &blocks), ("ENTITIES", &entities)]);
    for room in [NO_ROOM, Room::default()] {
        let read = |chunk_bytes, free| {
            let room = Room { chunk_bytes, ..room };
            let read = with_free(Some(free), None, || import_impl(Source::Borrowed(&bytes), &ImportOptions::default(), &Xrefs::none(), false, room));
            let read = read.unwrap().0;
            (read.document.node_count(), read.warnings)
        };
        let cut = |warnings: &[String]| warnings.iter().any(|w| w.contains("64 MB of text"));
        let one = read(64 << 20, 0);
        assert!(cut(&one.1), "{:?}", one.1);
        let (nodes, warnings) = read(40 << 10, CHUNK_MEMORY + SPARE_MEMORY);
        assert_eq!((nodes > one.0, cut(&warnings)), (true, false), "{warnings:?}");
        assert_eq!(read(40 << 10, CHUNK_MEMORY + SPARE_MEMORY - 1), one, "it opens as a drawing of one chunk does");
    }
}

/// The copies of array inserts past what one chunk may make need free memory too, whether the drawing's
/// entities are held in memory or read in batches. Without it the drawing opens, with those left out.
#[cfg(not(target_family = "wasm"))]
#[test]
fn the_copies_of_array_inserts_past_one_chunk_need_free_memory() {
    let array = [(0, "INSERT"), (8, "0"), (2, "B"), (10, "0"), (20, "0"), (70, "100"), (71, "100"), (44, "1"), (45, "1")];
    let bytes = file(&[("ENTITIES", &array.repeat(201))]);
    for room in [Room::default(), NO_ROOM] {
        let room = Room { chunk_bytes: 1 << 10, ..room };
        let limited = |free| {
            let read = with_free(Some(free), None, || import_impl(Source::Borrowed(&bytes), &ImportOptions::default(), &Xrefs::none(), false, room));
            read.unwrap().0.warnings.iter().any(|w| w == MANY_ARRAYS)
        };
        assert_eq!([limited(0), limited(CHUNK_MEMORY + SPARE_MEMORY)], [true, false]);
    }
}

/// Multilines whose names go past what one chunk may have are drawn while there is memory, and are left out
/// with a warning when there isn't, as they were when no drawing could have more.
#[cfg(not(target_family = "wasm"))]
#[test]
fn the_names_of_multilines_past_one_chunk_need_free_memory() {
    // Up to 5 copies of a layer name of 1,000 bytes each: about 200 KB against the 64 KB that tests allow.
    let layer = "W".repeat(1000);
    let mut one = vec![(0, "MLINE"), (8, layer.as_str()), (2, "Wall"), (70, "1"), (71, "1")];
    for x in ["0", "100"] {
        one.extend([(11, x), (21, "0"), (12, "1"), (22, "0"), (13, "0"), (23, "1")]);
        one.extend([(74, "2"), (41, "5"), (41, "0"), (75, "0"), (74, "2"), (41, "-5"), (41, "0"), (75, "0")]);
    }
    let bytes = file(&[("ENTITIES", &one.repeat(40))]);
    let read = |free| {
        let room = Room { chunk_bytes: 1 << 10, ..Room::default() };
        let options = ImportOptions::default();
        let read = with_free(Some(free), None, || import_impl(Source::Borrowed(&bytes), &options, &Xrefs::none(), false, room));
        let read = read.unwrap().0;
        let drawn: usize = read.document.layers.iter().map(|layer| layer.children().map_or(0, Vec::len)).sum();
        (drawn, read.warnings.iter().any(|w| w == NO_ROOM_FOR_NAMES))
    };
    assert_eq!(read(CHUNK_MEMORY + SPARE_MEMORY), (40, false));
    let (drawn, warned) = read(0);
    assert!((1..40).contains(&drawn) && warned, "{drawn} drawn, warned: {warned}");
}

/// Array inserts in a paper layout's own block check available memory in the batched path.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_batched_paper_layout_block_checks_available_memory() {
    let array = [(0, "INSERT"), (8, "0"), (2, "B"), (10, "0"), (20, "0"), (70, "100"), (71, "100"), (44, "1"), (45, "1")];
    let mut block = vec![(0, "BLOCK"), (8, "0"), (2, "*Paper_Space"), (70, "0"), (10, "0"), (20, "0")];
    block.extend(array.repeat(201));
    block.push((0, "ENDBLK"));
    let mut paper = LINE.to_vec();
    paper.push((67, "1"));
    let bytes = file(&[("BLOCKS", &block), ("ENTITIES", &paper)]);
    let room = Room { chunk_bytes: 1 << 10, ..NO_ROOM };
    let source = Source::Borrowed(&bytes);
    let parts = Parts::read(source, room, Want::Art).unwrap();
    assert!(parts.not_held().is_some());
    let options = ImportOptions { layout: Some("Layout1".into()), ..ImportOptions::default() };
    let limited = |free| {
        let read = with_free(Some(free), None, || import_impl(source, &options, &Xrefs::none(), false, room));
        read.unwrap().0.warnings.iter().any(|w| w == MANY_ARRAYS)
    };
    assert_eq!([limited(0), limited(CHUNK_MEMORY + SPARE_MEMORY)], [true, false]);
}

#[test]
fn a_file_that_is_cut_short_says_so_when_it_is_read_in_batches() {
    let whole = lines(3);
    let text = String::from_utf8(whole).unwrap();
    let no_end = text.strip_suffix("  0\nEOF\n").unwrap();
    let r = alike(no_end.as_bytes(), &ImportOptions::default());
    assert!(r.warnings.iter().any(|w| w.contains("end-of-file marker is missing")), "{:?}", r.warnings);
    let damaged = format!("{no_end}not a group code\nLINE\n");
    let r = alike(damaged.as_bytes(), &ImportOptions::default());
    assert!(r.warnings.iter().any(|w| w.contains("the file is damaged at line")), "{:?}", r.warnings);
}

#[test]
fn a_drawing_in_memory_is_not_drawn_once_it_is_canceled() {
    let bytes = lines(50);
    let parts = Parts::read(Source::Borrowed(&bytes), Room::default(), Want::Art).unwrap();
    let d = reader::Drawing::read(parts.document());
    let options = ImportOptions::default();
    let draw = || build::Build::new(&d, &options).run(&d.layouts[0], &parts, (1.0, 1.0), false).map(|b| b.document.node_count());
    assert!(draw().unwrap() >= 50);
    let token = CancelToken::new();
    token.cancel();
    assert_eq!(scope(&token, None, draw), Err(parts::CANCELED.to_string()));
}

#[test]
fn a_read_in_batches_reports_its_progress_and_stops_when_it_is_canceled() {
    let bytes = lines(50);
    let read =
        || import_impl(Source::Borrowed(&bytes), &ImportOptions::default(), &Xrefs::none(), false, NO_ROOM).map(|(r, _)| r.document.node_count());
    let seen = Rc::new(RefCell::new(vec![]));
    let sink = |then: Box<dyn Fn()>| -> ProgressSink {
        let seen = Rc::clone(&seen);
        Rc::new(move |done, total, what: &str| {
            if what == READ_STEP {
                seen.borrow_mut().push((done, total));
                then();
            }
        })
    };
    let nodes = scope(&CancelToken::new(), Some(sink(Box::new(|| ()))), read).unwrap();
    assert!(nodes >= 50, "{nodes}");
    let steps = seen.take();
    assert!(steps.len() > 2 && steps.is_sorted(), "{steps:?}");
    let size = bytes.len() as u64;
    assert_eq!(steps.last(), Some(&(size, size)));
    assert!(steps.iter().all(|(_, total)| *total == size), "{steps:?}");

    let token = CancelToken::new();
    let cancel = token.clone();
    let read = scope(&token, Some(sink(Box::new(move || cancel.cancel()))), read);
    assert_eq!(read, Err(parts::CANCELED.to_string()));
    assert_eq!(seen.borrow().len(), 1, "stopped at its first step");
}

#[test]
fn a_read_can_be_canceled_during_either_later_pass() {
    let mut entities = vec![(0, "LEADER"), (8, "0"), (340, "B7"), (10, "0"), (20, "0"), (10, "9"), (20, "9")];
    entities.extend([(0, "MTEXT"), (5, "B7"), (8, "0"), (10, "9"), (20, "9"), (40, "5"), (1, "Note")]);
    entities.extend(LINE.repeat(50));
    let bytes = file(&[("ENTITIES", &entities)]);
    let source = Source::Borrowed(&bytes);
    let size = source.len();
    for (from, to) in [(parts::READ, parts::TEXTS), (parts::TEXTS, STEPS)] {
        let start = size * from / STEPS;
        let end = size * to / STEPS;
        let token = CancelToken::new();
        let cancel = token.clone();
        let sink: ProgressSink = Rc::new(move |done, total, what| {
            if what == READ_STEP && total == size && start < done && done < end {
                cancel.cancel();
            }
        });
        let result = scope(&token, Some(sink), || import_impl(source, &ImportOptions::default(), &Xrefs::none(), false, NO_ROOM));
        assert!(token.is_cancelled(), "no progress inside pass {from}..{to}");
        assert_eq!(result.err().as_deref(), Some(parts::CANCELED), "pass {from}..{to}");
    }
}

#[test]
fn a_read_can_be_canceled_at_its_final_report() {
    let bytes = lines(3);
    let token = CancelToken::new();
    let cancel = token.clone();
    let sink: ProgressSink = Rc::new(move |done, total, what| {
        if what == READ_STEP && done == total {
            cancel.cancel();
        }
    });
    let result = scope(&token, Some(sink), || import(&bytes, &ImportOptions::default()));
    assert_eq!(result.err().as_deref(), Some(parts::CANCELED));
}
