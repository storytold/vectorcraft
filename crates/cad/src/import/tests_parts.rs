//! Drawings whose entities are read again in batches come in as those read at once, within the room
//! the read has, and a read reports how far it is and stops when it is canceled.

use std::cell::RefCell;
use std::rc::Rc;

use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};

use super::parts::Size;
use super::*;

/// Every entity in a batch of its own, and none kept in memory.
const NO_ROOM: Room = Room { batch_bytes: 1, batches: 0, tags: 1 << 20, bytes: 1 << 30 };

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

#[test]
fn a_drawing_past_its_room_in_memory_is_read_again_or_refused() {
    let bytes = lines(20);
    // Each line is a batch of nine group codes: some of them fit, not all.
    let room = Room { batch_bytes: 1, batches: usize::MAX, tags: 40, ..Room::default() };
    let read = |room, want| Parts::read(Source::Borrowed(&bytes), room, want).map(|parts| parts.not_held().is_some());
    assert_eq!(read(room, Want::Art), Ok(true));
    let refused = Err("the drawing is too large to open".to_string());
    assert_eq!(read(room, Want::Whole), refused);
    assert_eq!(read(Room { tags: 1 << 10, ..room }, Want::Whole), Ok(false));
    // One batch alone doesn't fit.
    assert_eq!(read(Room { tags: 5, ..room }, Want::Art), refused);
    // The memory they take counts too.
    let of_lines = Size::of(&craft_dxf::parse(&bytes).unwrap()).bytes;
    let room = Room { tags: 1 << 10, ..room };
    assert_eq!(read(Room { bytes: of_lines / 2, ..room }, Want::Art), Ok(true));
    assert_eq!(read(Room { bytes: of_lines / 2, ..room }, Want::Whole), refused);
    assert_eq!(read(Room { bytes: 10, ..room }, Want::Art), refused);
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
#[test]
fn the_layouts_of_a_drawing_of_many_leaders_are_read_in_little_room() {
    let leader = [(0, "LEADER"), (8, "0"), (340, "B7"), (10, "0"), (20, "0"), (10, "9"), (20, "9")];
    let bytes = file(&[("ENTITIES", &leader.repeat(20))]);
    let room = Room { tags: 40, ..NO_ROOM };
    assert!(Parts::read(Source::Borrowed(&bytes), room, Want::Info).is_ok());
    assert_eq!(Parts::read(Source::Borrowed(&bytes), room, Want::Art).err().as_deref(), Some("the drawing is too large to open"));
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
