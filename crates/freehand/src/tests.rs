use super::synth::ShapeDamage;
use super::*;

#[test]
fn pict_fixture_keeps_long_headers_and_aligns_the_document_tail() {
    for len in [18, 19, 23] {
        let picture = vec![0x7b; len];
        let file = synth::with_pict_header(&picture).expect("picture fits");
        assert_eq!(&file[512..512 + len], picture.as_slice());
        assert!(read(&file, Limits::default()).is_ok(), "Data record and trailer stay aligned");
    }
    let too_large = vec![0; usize::from(u16::MAX) * 4];
    assert!(synth::with_pict_header(&too_large).is_err());
}

// Exercise the same entry points with ordinary tests and cargo-fuzz.
#[path = "../fuzz/fuzz_targets/read.rs"]
mod fuzz_read;
#[path = "../fuzz/fuzz_targets/synth.rs"]
mod fuzz_synth;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-4
}

fn flat(items: &[Item], out: &mut Vec<Item>) {
    for item in items {
        match item {
            Item::Group(kids) | Item::ClipGroup { children: kids, .. } => {
                out.push(item.clone());
                flat(kids, out);
            }
            other => out.push(other.clone()),
        }
    }
}

#[test]
fn demo_file_is_detected_and_places_art_on_the_page() {
    let bytes = synth::demo();
    assert!(is_freehand(&bytes));
    assert!(!is_freehand(b"%PDF-1.4"));
    let doc = read(&bytes, Limits::default()).expect("synthetic file");
    assert!(doc.warnings.is_empty(), "{:?}", doc.warnings);
    assert_eq!(doc.pages.len(), 1);
    assert!(near(doc.pages[0].width, 200.0) && near(doc.pages[0].height, 100.0));
    assert!(near(doc.pages[0].x, 0.0) && near(doc.pages[0].y, 0.0));
    assert_eq!(doc.layers.len(), 1);
    assert_eq!(doc.layers[0].name, "Ink");
    assert!(doc.layers[0].visible && !doc.layers[0].locked);

    let mut items = Vec::new();
    flat(&doc.layers[0].items, &mut items);
    let paths: Vec<&Path> = items
        .iter()
        .filter_map(|i| match i {
            Item::Path(p) => Some(p),
            _ => None,
        })
        .collect();
    assert!(paths.len() >= 3, "path, rectangle and oval, got {}", paths.len());

    let drawn = paths.iter().find(|p| p.stroke.as_ref().is_some_and(|s| near(s.width, 2.0))).expect("stroked path");
    assert!(drawn.even_odd);
    let Fill::Solid(fill) = &drawn.fill else { panic!("solid fill") };
    assert!(near(fill.r, 1.0) && near(fill.g, 0.0) && near(fill.b, 0.0));
    let stroke = drawn.stroke.as_ref().expect("stroke");
    assert!(near(stroke.color.b, 1.0) && near(stroke.color.r, 0.0));
    assert_eq!(stroke.dash.len(), 2);
    assert!(near(stroke.dash[0], 8.0) && near(stroke.dash[1], 4.0));
    let end = drawn.subpaths[0].cubics.last().expect("segment").get(2).copied().expect("end");
    assert!(near(drawn.subpaths[0].start[0], 15.0) && near(drawn.subpaths[0].start[1], 84.0), "{:?}", drawn.subpaths[0].start);
    assert!(near(end[0], 15.0) && near(end[1], 84.0), "closed back to the start, {end:?}");
    let far = drawn.subpaths[0].cubics.first().expect("first").get(2).copied().expect("corner");
    assert!(near(far[0], 35.0) && near(far[1], 74.0), "{far:?}");

    assert!(paths.iter().any(|p| matches!(p.fill, Fill::Linear { .. })));
}

#[test]
fn gradient_angle_and_centre_follow_the_group_transform() {
    for (matrix, degrees, x, y) in [
        ([1.0, 0.0, 0.0, 1.0], 30.0, 0.25, 0.375),
        ([0.0, -1.0, 1.0, 0.0], 120.0, 0.375, 0.75),
        ([-1.0, 0.0, 0.0, 1.0], 150.0, 0.75, 0.375),
        ([1.0, -1.0, 1.0, 1.0], 75.0, 17.5 / 60.0, 37.5 / 60.0),
    ] {
        let doc = read(&synth::grouped_gradients(matrix, 30.0), Limits::default()).expect("grouped gradients");
        let layer = doc.layers.first().expect("layer");
        let [Item::Group(group), Item::Group(symbol)] = layer.items.as_slice() else { panic!("expected group and symbol") };
        for (children, expected_angle, expected_x) in [(group, degrees, x), (symbol, 180.0 - degrees, 1.0 - x)] {
            let [Item::Path(square), Item::Path(rect)] = children.as_slice() else { panic!("expected two shapes") };
            let Fill::Linear { angle, .. } = &square.fill else { panic!("linear fill") };
            let Fill::Radial { cx, cy, .. } = &rect.fill else { panic!("radial fill") };
            assert!(near(*angle, expected_angle), "{matrix:?}: angle {angle}");
            assert!(near(*cx, expected_x) && near(*cy, y), "{matrix:?}: centre {cx}, {cy}");
        }
    }
}

#[test]
fn a_contour_gradient_opens_with_its_last_color_at_the_center() {
    for version in [10, 11] {
        let doc = read(&synth::contour_gradient(version), Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
        let mut items = Vec::new();
        flat(&doc.layers[0].items, &mut items);
        let radial: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                Item::Path(Path { fill: Fill::Radial { cx, cy, stops }, .. }) => Some((*cx, *cy, stops)),
                _ => None,
            })
            .collect();
        let [(cx, cy, stops)] = radial.as_slice() else { panic!("v{version}: expected one radial fill, got {}", radial.len()) };
        assert!(near(*cx, 0.25) && near(*cy, 0.375), "v{version}: center {cx}, {cy}");
        let [center, outline] = stops.as_slice() else { panic!("v{version}: expected two stops, got {}", stops.len()) };
        assert!(near(center.offset, 0.0) && near(center.color.b, 1.0) && near(center.color.r, 0.0), "v{version}: {center:?}");
        assert!(near(outline.offset, 1.0) && near(outline.color.r, 1.0) && near(outline.color.b, 0.0), "v{version}: {outline:?}");
        assert!(doc.warnings.iter().any(|w| w.contains("contour gradients were drawn as radial gradients")), "v{version}: {:?}", doc.warnings);
    }
}

#[test]
fn a_contour_gradient_in_freehand_8_and_9_is_refused_by_name() {
    for version in [8, 9] {
        assert_eq!(
            message(&synth::contour_gradient(version)),
            "the FreeHand file has a contour gradient, which cannot be read from this FreeHand version",
            "v{version}"
        );
    }
}

#[test]
fn linear_gradient_is_normal_to_the_transformed_bands() {
    // The local square is 10 by 10. Its origin maps to (80, 95) on the y-down page.
    for (matrix, input, degrees, from, to) in [
        ([1.0, -1.0, 1.0, 1.0], 0.0, 45.0, [75.0, 90.0], [85.0, 80.0]),
        ([2.0, 0.0, 0.0, 1.0], 45.0, 2.0_f64.atan().to_degrees(), [80.0, 95.0], [88.0, 79.0]),
        ([1.0, 1.0, 0.0, 1.0], 0.0, -45.0, [85.0, 90.0], [90.0, 95.0]),
        ([2.0, 0.0, 0.0, 0.0], 0.0, 0.0, [80.0, 95.0], [100.0, 95.0]),
        ([0.0; 4], 0.0, 0.0, [80.0, 95.0], [80.0, 95.0]),
    ] {
        let doc = read(&synth::grouped_gradients(matrix, input), Limits::default()).unwrap();
        let Some(Item::Group(group)) = doc.layers.first().and_then(|layer| layer.items.first()) else { panic!("group") };
        let Some(Item::Path(square)) = group.first() else { panic!("square") };
        let Fill::Linear { angle, start, end, .. } = &square.fill else { panic!("linear fill") };
        assert!(near(*angle, degrees), "{matrix:?}: angle {angle}");
        assert!(near(start[0], from[0]) && near(start[1], from[1]), "{matrix:?}: start {start:?}");
        assert!(near(end[0], to[0]) && near(end[1], to[1]), "{matrix:?}: end {end:?}");
    }
}

fn message(bytes: &[u8]) -> String {
    read(bytes, Limits::default()).unwrap_err().to_string()
}

#[test]
fn garbage_and_a_truncated_header_are_errors() {
    assert_eq!(message(b""), "the FreeHand file is empty");
    assert_eq!(message(b"A"), "the FreeHand file is cut off in the header");
    assert_eq!(message(b"AG"), "the FreeHand file is cut off in the header");
    assert_eq!(message(b"AGD"), "the FreeHand file is cut off in the header");
    assert_eq!(message(b"AGD4"), "the FreeHand file is cut off in the header");
    assert_eq!(message(b"not a file"), "not a FreeHand file");
    assert_eq!(message(b"XXXX"), "not a FreeHand file");
}

#[test]
fn an_unknown_record_type_is_refused() {
    let mut bytes = synth::demo();
    let index = bytes.windows(6).position(|name| name == b"MName\0").expect("referenced type");
    bytes[index..index + 5].copy_from_slice(b"Other");
    assert_eq!(message(&bytes), "the FreeHand file has a record whose size is not known");
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config { cases: 32, failure_persistence: None, ..proptest::test_runner::Config::default() })]

    #[test]
    fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..2048)) {
        let result = fuzz_read::exercise(&bytes);
        assert!(result.is_err() || is_freehand(&bytes));
    }

    #[test]
    fn mutated_demo_never_panics(
        edits in proptest::collection::vec((0usize..4000, proptest::prelude::any::<u8>()), 0..12),
        macbinary in proptest::prelude::any::<bool>(),
    ) {
        let mut bytes = if macbinary { synth::macbinary(b"Drawing", &synth::demo()) } else { synth::demo() };
        let n = bytes.len().max(1);
        for (at, b) in edits {
            if let Some(slot) = bytes.get_mut(at % n) {
                *slot = b;
            }
        }
        let result = fuzz_read::exercise(&bytes);
        assert!(result.is_err() || is_freehand(&bytes));
    }

    // Group A_k names List[A_{k-1}, A_{k-1}]. Level 63 is weighted so that shape is in the run.
    // The work budget is tightened: the default would still stop, after millions of items.
    #[test]
    fn shared_record_chains_stay_inside_the_work_budget(
        levels in proptest::prop_oneof![4 => proptest::prelude::Just(63u32), 1 => 1u32..64u32],
    ) {
        let limits = Limits { max_items: 4_096, ..Limits::default() };
        let result = read(&synth::shared_groups(levels), limits);
        match result {
            Ok(doc) => {
                let n: usize = doc.layers.iter().map(|layer| count_items(&layer.items)).sum();
                assert!(n <= limits.max_items, "level {levels} built {n} items, budget {}", limits.max_items);
            }
            Err(err) => {
                let msg = err.to_string();
                assert!(msg.contains("can be read") || msg.contains("limit"), "{msg}");
            }
        }
    }

    // Many modest paths. The large count is weighted so the combined geometry is in the run.
    // The geometry budget is tightened: each path is small, and the total is what must stop.
    #[test]
    fn many_modest_paths_stay_inside_the_geometry_budget(
        paths in proptest::prop_oneof![4 => proptest::prelude::Just(2_000u32), 1 => 1u32..32],
        nodes in 2u32..9,
    ) {
        let limits = Limits { max_geometry: 128, ..Limits::default() };
        let result = read(&synth::many_paths(paths, nodes), limits);
        match result {
            Ok(doc) => {
                let n = doc.layers.iter().map(|layer| count_cubics(&layer.items)).sum::<usize>();
                assert!(n <= limits.max_geometry, "{paths} paths built {n} cubics, budget {}", limits.max_geometry);
            }
            Err(err) => {
                let msg = err.to_string();
                assert!(msg.contains("path geometry") || msg.contains("more objects"), "{msg}");
            }
        }
    }

    // One compound path. Level-style weighting: thousands of children, or a handful.
    // Both the object budget and the geometry budget are tightened.
    #[test]
    fn compound_children_stay_inside_the_work_and_geometry_budgets(
        children in proptest::prop_oneof![4 => proptest::prelude::Just(2_000u32), 1 => 1u32..32],
        nodes in 2u32..9,
    ) {
        // The child list has to parse, so the object cap stays above that list. The geometry
        // cap is what a long child list runs into. A second copy of the compound is what
        // runs into the object cap; that shape is the unit test below.
        let limits = Limits { max_geometry: 128, ..Limits::default() };
        let result = read(&synth::compound_children(children, nodes), limits);
        match result {
            Ok(doc) => {
                let n = doc.layers.iter().map(|layer| count_cubics(&layer.items)).sum::<usize>();
                assert!(n <= limits.max_geometry, "{children} children built {n} cubics, budget {}", limits.max_geometry);
            }
            Err(err) => {
                let msg = err.to_string();
                assert!(msg.contains("path geometry") || msg.contains("more objects"), "{msg}");
            }
        }
    }
}

fn group_depth(items: &[Item]) -> usize {
    items
        .iter()
        .map(|item| match item {
            Item::Group(kids) | Item::ClipGroup { children: kids, .. } => 1 + group_depth(kids),
            _ => 0,
        })
        .max()
        .unwrap_or(0)
}

fn count_groups(items: &[Item]) -> usize {
    items
        .iter()
        .map(|item| match item {
            Item::Group(kids) | Item::ClipGroup { children: kids, .. } => 1 + count_groups(kids),
            _ => 0,
        })
        .sum()
}

fn count_items(items: &[Item]) -> usize {
    items
        .iter()
        .map(|item| {
            1 + match item {
                Item::Group(kids) | Item::ClipGroup { children: kids, .. } => count_items(kids),
                _ => 0,
            }
        })
        .sum()
}

fn path_cubics(path: &Path) -> usize {
    path.subpaths.iter().map(|sub| sub.cubics.len()).sum()
}

fn count_cubics(items: &[Item]) -> usize {
    items
        .iter()
        .map(|item| match item {
            Item::Group(kids) => count_cubics(kids),
            Item::ClipGroup { clip, children } => path_cubics(clip) + count_cubics(children),
            Item::Blend { ends, .. } => count_cubics(&ends[..]),
            Item::Path(path) | Item::Compound(path) => path_cubics(path),
            Item::Text(_) | Item::Image(_) => 0,
        })
        .sum()
}

fn count_paths(items: &[Item]) -> usize {
    items
        .iter()
        .map(|item| match item {
            Item::Path(_) => 1,
            Item::Group(kids) | Item::ClipGroup { children: kids, .. } => count_paths(kids),
            Item::Blend { ends, .. } => count_paths(&ends[..]),
            Item::Compound(_) | Item::Text(_) | Item::Image(_) => 0,
        })
        .sum()
}

#[test]
fn supported_versions_open_to_the_same_drawing() {
    let base = read(&synth::demo_at(9), Limits::default()).expect("v9");
    for version in [8u8, 10, 11] {
        let doc = read(&synth::demo_at(version), Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
        assert_eq!(doc.pages, base.pages, "v{version} pages");
        assert_eq!(doc.layers, base.layers, "v{version} layer contents");
        assert!(doc.warnings.is_empty(), "v{version} {:?}", doc.warnings);
    }
}

#[test]
fn a_file_whose_layer_list_is_not_found_opens_with_a_warning() {
    for version in [9u8, 10] {
        let doc = read(&synth::without_layer_list(version), Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
        assert!(doc.layers.is_empty(), "v{version}");
        assert_eq!(doc.warnings, ["no layers were found, so no art was read (1)"], "v{version}");
    }
}

#[test]
fn old_freehand_versions_are_refused() {
    let tail = "VectorCraft opens FreeHand 8 to MX (11); open it in a newer FreeHand and save, or export it as EPS, PDF or AI";
    for (magic, n) in
        [(&b"acf3"[..], "1"), (b"FHD2", "2"), (b"FH31", "3"), (b"AGD0", "5"), (b"AGD1", "4 or 5"), (b"AGD2", "7"), (b"ALDUS LZW compressed", "1")]
    {
        assert!(is_freehand(magic), "{n}");
        let err = message(magic);
        assert_eq!(err, format!("unsupported FreeHand version {n}: {tail}"), "{err}");
    }
    assert!(is_freehand(b"FreeHand10"));
    assert_eq!(message(b"FreeHand10............"), "the FreeHand file is cut off in the header");
    assert!(is_freehand(b"FreeHand11"));
    let mut wrapped = vec![0x1C, 0x08, 0x0A, 0x80, 0x04];
    let inner = synth::demo();
    wrapped.extend(u32::try_from(inner.len()).unwrap_or(0).to_be_bytes());
    wrapped.extend(inner);
    assert!(is_freehand(&wrapped));
    assert!(read(&wrapped, Limits::default()).is_ok());
    let mut old = vec![0x1C, 0x08, 0x0A, 0x00, 0x04];
    old.extend(b"AGD2");
    assert!(is_freehand(&old));
    assert!(message(&old).starts_with("unsupported FreeHand version 7:"));
}

#[test]
fn a_wrapped_header_is_visible_before_the_whole_chunk_arrives() {
    let mut wrapped = vec![0x1C, 0x08, 0x0A, 0x80, 0x04];
    wrapped.extend(u32::MAX.to_be_bytes());
    wrapped.extend(synth::demo());
    assert!(crate::has_header(&wrapped[..13]));
    assert!(is_freehand(&wrapped));
    assert!(read(&wrapped, Limits::default()).is_err(), "a truncated wrapper must still be rejected");
}

fn chunk_wrapped(drawing: &[u8]) -> Vec<u8> {
    let mut file = vec![0x1C, 0x08, 0x0A, 0x80, 0x04];
    file.extend(u32::try_from(drawing.len()).unwrap().to_be_bytes());
    file.extend(drawing);
    file
}

#[test]
fn a_drawing_in_a_macbinary_file_opens_like_the_drawing_itself() {
    // Version 8 stores its records raw and later versions compress them.
    for version in [8, 11] {
        let drawing = synth::demo_at(version);
        let bare = read(&drawing, Limits::default()).unwrap();
        for inner in [chunk_wrapped(&drawing), drawing] {
            let file = synth::macbinary(b"Drawing", &inner);
            assert!(is_freehand(&file) && crate::has_header(&file), "v{version}");
            assert!(has_drawing_structure(&file) && may_be_drawing(&file), "v{version}");
            let doc = read(&file, Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
            assert_eq!((&doc.pages, &doc.layers, &doc.warnings), (&bare.pages, &bare.layers, &bare.warnings), "v{version}");
        }
    }
}

/// Reads `file` in parts after its first `head` bytes, with the offsets that it was read from.
fn in_parts(file: &[u8], head: usize) -> (Result<Document, Error>, Vec<u64>) {
    let (read, parts) = with_parts(file, head);
    (read, parts.into_iter().map(|(at, _)| at).collect())
}

/// [`in_parts`] with the number of bytes that were read from each offset.
fn with_parts(file: &[u8], head: usize) -> (Result<Document, Error>, Vec<(u64, usize)>) {
    struct Counted<'a> {
        bytes: &'a [u8],
        parts: &'a std::cell::RefCell<Vec<(u64, usize)>>,
        part: usize,
    }
    impl std::io::Read for Counted<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let n = self.bytes.read(out)?;
            self.parts.borrow_mut()[self.part].1 += n;
            Ok(n)
        }
    }
    let parts = std::cell::RefCell::new(vec![]);
    let from = |at: u64| {
        parts.borrow_mut().push((at, 0));
        let part = parts.borrow().len() - 1;
        Counted { bytes: &file[usize::try_from(at).unwrap()..], parts: &parts, part }
    };
    let read = crate::read_parts(&file[..head.min(file.len())], file.len() as u64, from, Limits::default());
    (read, parts.into_inner())
}

#[test]
fn a_file_read_in_parts_gives_the_same_drawing_or_error() {
    for version in 8..=11 {
        let drawing = synth::demo_at(version);
        let wrapped = chunk_wrapped(&drawing);
        let both = synth::macbinary(b"Drawing", &wrapped);
        // Each with the length of what comes before the compressed records.
        for (file, header) in [(drawing, 12), (wrapped, 9 + 12), (both, 128 + 9 + 12)] {
            let whole = read(&file, Limits::default());
            assert!(whole.is_ok(), "v{version}");
            let dictionary = header as u64 - 12 + u64::from(u32::from_be_bytes(file[header - 4..header].try_into().unwrap()));
            assert_eq!(in_parts(&file, header), (whole.clone(), vec![header as u64, dictionary]), "v{version}: the records, then the dictionary");
            assert_eq!(in_parts(&file, header - 1), (whole.clone(), vec![0]), "v{version}: a header past the first bytes");
            assert_eq!(in_parts(&file, file.len()), (whole, vec![]), "v{version}: all of it is in the first bytes");

            let mut damaged = file.clone();
            damaged[header..header + 4].fill(0xff);
            let cuts = [header + 1, usize::try_from(dictionary).unwrap() + 1, file.len() - 1];
            for bad in cuts.map(|cut| &file[..cut]).into_iter().chain([damaged.as_slice()]) {
                assert_eq!(in_parts(bad, header).0, read(bad, Limits::default()), "v{version}: {} bytes", bad.len());
            }
        }
    }
}

#[test]
fn a_long_trailer_is_left_out_and_a_long_dictionary_is_read_to_its_end() {
    let drawing = synth::demo_at(11);
    let whole = read(&drawing, Limits::default()).unwrap();
    let dictionary = u32::from_be_bytes(drawing[8..12].try_into().unwrap()) as usize;

    let mut trailer = drawing.clone();
    trailer.resize(drawing.len() + (6 << 20), 7);
    let (read_back, parts) = with_parts(&trailer, 12);
    let [(12, records), tail] = parts[..] else { panic!("{parts:?}") };
    assert_eq!((read_back.as_ref(), tail), (Ok(&whole), (dictionary as u64, 4 << 20)));
    assert!(records <= dictionary - 12, "{records} bytes of records");

    // Six more names of a megabyte each, which no record uses, come first in the dictionary.
    let count = u16::from_be_bytes([drawing[dictionary], drawing[dictionary + 1]]);
    let mut named = drawing[..dictionary].to_vec();
    named.extend((count + 6).to_be_bytes());
    named.extend(&drawing[dictionary + 2..dictionary + 4]);
    for id in 0xFFF0..0xFFF6u16 {
        named.extend(id.to_be_bytes());
        named.resize(named.len() + (1 << 20) - 1, b'a');
        named.push(0);
    }
    named.extend(&drawing[dictionary + 4..]);
    let (read_back, parts) = with_parts(&named, 12);
    let at = dictionary as u64;
    assert_eq!((read_back.as_ref(), &parts[1..]), (Ok(&whole), &[(at, 4 << 20), (at, named.len() - dictionary)][..]));

    // A name without an end is told by the first part, and the rest of the file is left out.
    let mut endless = drawing[..dictionary].to_vec();
    endless.extend([0, 1, 0, 0, 0, 1]);
    endless.resize(dictionary + (12 << 20), b'a');
    let (read_back, parts) = with_parts(&endless, 12);
    assert_eq!((&read_back, &parts[1..]), (&read(&endless, Limits::default()), &[(at, 4 << 20)][..]));
    assert_eq!(read_back, Err("the FreeHand file has a name longer than can be read".into()));
}

#[test]
fn a_file_that_cannot_be_read_any_further_says_why() {
    use std::io::ErrorKind::{InvalidData, InvalidInput, Other, UnexpectedEof};
    struct Gone(std::io::ErrorKind);
    impl std::io::Read for Gone {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(self.0, "the disk is gone"))
        }
    }
    for version in [8, 11] {
        let file = synth::demo_at(version);
        for (head, kind) in [(0, Other), (12, Other), (12, InvalidData), (12, InvalidInput), (12, UnexpectedEof)] {
            let read = crate::read_parts(&file[..head], file.len() as u64, |_| Gone(kind), Limits::default());
            assert_eq!(read, Err("the disk is gone".into()), "v{version}, {head} bytes at hand, {kind}");
        }
    }
}

#[test]
fn a_file_that_ends_or_fails_before_its_length_is_an_error() {
    use std::io::Read as _;
    for version in [8, 11] {
        let file = synth::demo_at(version);
        let dictionary = u64::from(u32::from_be_bytes(file[8..12].try_into().unwrap()));
        let ended = |ends: u64| {
            let from = |at: u64| file[usize::try_from(at).unwrap()..].take(if at == ends { 3 } else { u64::MAX });
            crate::read_parts(&file[..12], file.len() as u64, from, Limits::default())
        };
        assert!(ended(u64::MAX).is_ok(), "v{version}");
        let records = if version == 8 { "'s data block runs past the end of the file" } else { " is cut off in its compressed data" };
        assert_eq!(ended(12), Err(format!("the FreeHand file{records}").into()), "v{version}");
        assert_eq!(ended(dictionary), Err("the FreeHand file's data block runs past the end of the file".into()), "v{version}");
    }
}

/// A trailer of several times the part that is read first is not read for an error that more bytes
/// don't change.
#[test]
fn a_dictionary_past_the_limit_is_refused_after_one_read() {
    let mut file = synth::demo_at(11);
    let dictionary = u32::from_be_bytes(file[8..12].try_into().unwrap()) as usize;
    file[dictionary..dictionary + 2].fill(0xff);
    file.resize(file.len() + (12 << 20), 7);
    let (refused, offsets) = in_parts(&file, 12);
    assert_eq!(refused, Err("the FreeHand file claims a dictionary larger than can be read".into()));
    assert_eq!(offsets, [12, dictionary as u64]);
}

#[test]
fn an_interrupted_read_goes_on() {
    struct Interrupted<'a>(&'a [u8], bool);
    impl std::io::Read for Interrupted<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            self.1 = !self.1;
            let n = out.len().min(50);
            if self.1 { Err(std::io::ErrorKind::Interrupted.into()) } else { self.0.read(&mut out[..n]) }
        }
    }
    for version in [8, 11] {
        let file = synth::demo_at(version);
        let from = |at: u64| Interrupted(&file[usize::try_from(at).unwrap()..], false);
        let read_back = crate::read_parts(&file[..12], file.len() as u64, from, Limits::default());
        assert_eq!(read_back, read(&file, Limits::default()), "v{version}");
        assert!(read_back.is_ok(), "v{version}");
    }
}

#[test]
fn a_record_stream_past_the_limit_is_refused_in_parts_too() {
    let limits = Limits { max_decompressed: 100, max_stream: 100, ..Limits::default() };
    for version in [8, 11] {
        let file = synth::demo_at(version);
        let from = |at: u64| &file[usize::try_from(at).unwrap()..];
        let read = crate::read_parts(&file[..12], file.len() as u64, from, limits);
        assert_eq!(read, Err("the FreeHand file decompresses past the safety limit".into()), "v{version}");
    }
}

#[test]
fn first_bytes_past_the_length_of_the_file_are_left_out() {
    let file = synth::demo();
    let from = |at: u64| -> &[u8] { panic!("read from {at}") };
    let read = |len: usize| crate::read_parts(&file, len as u64, from, Limits::default());
    assert_eq!(read(0), Err("the FreeHand file is empty".into()));
    assert_eq!(read(20), Err("the FreeHand file's data block runs past the end of the file".into()));
}

#[test]
fn a_file_past_the_limit_is_refused_before_it_is_read() {
    let file = synth::demo();
    let limits = Limits { max_input: file.len() - 1, ..Limits::default() };
    for head in [0, 12] {
        let from = |at: u64| -> &[u8] { panic!("read from {at}") };
        let read = crate::read_parts(&file[..head], file.len() as u64, from, limits);
        assert_eq!(read, Err("the FreeHand file is larger than can be read".into()));
    }
}

#[test]
fn a_prefix_that_starts_with_a_chunk_may_wrap_a_drawing() {
    // Another chunk comes first, and the prefix ends inside it.
    let mut file = vec![0x1C, 0, 1, 0x80, 4, 0, 0, 0, 100];
    file.resize(9 + 100, 0);
    file.extend(chunk_wrapped(&synth::demo_at(11)));
    assert!(has_drawing_structure(&file));
    assert!(may_wrap_drawing(&file[..100]) && !may_be_drawing(&file[..100]), "nothing of the drawing has arrived");
    assert!(may_wrap_drawing(&synth::macbinary(b"Drawing", &file)[..200]));
    assert!(may_wrap_drawing(&[0x1C, 0, 1, 0, 20]), "a short chunk");
    assert!(!may_wrap_drawing(&[0x1C, 0, 1, 0x80, 3]), "no chunk has a length of three bytes");
    assert!(!may_wrap_drawing(&synth::demo_at(11)) && !may_wrap_drawing(b""));
}

#[test]
fn a_macbinary_file_reports_what_is_wrong_with_its_data_fork() {
    let drawing = synth::demo_at(11);
    let file = synth::macbinary(b"Drawing", &drawing);
    let cut = &file[..128 + 40];
    assert!(is_freehand(cut) && may_be_drawing(cut) && !has_drawing_structure(cut));
    assert_eq!(message(cut), "the FreeHand file's data block runs past the end of the file");
    assert_eq!(message(&file[..128]), "the FreeHand file is cut off in the header");
    assert!(message(&synth::macbinary(b"Drawing", b"AGD2")).starts_with("unsupported FreeHand version 7:"));

    // The drawing is looked for at the start of the data fork only.
    let mut later = vec![0; 16];
    later.extend(&drawing);
    let later = synth::macbinary(b"Drawing", &later);
    assert!(!is_freehand(&later) && !may_be_drawing(&later));
    assert_eq!(message(&later), "not a FreeHand file");
    // Nor does a damaged header lead to it.
    let mut damaged = file;
    damaged[2] ^= 1;
    assert!(!is_freehand(&damaged));
    assert_eq!(message(&damaged), "not a FreeHand file");
}

#[test]
fn a_macbinary_file_named_after_freehand_is_not_a_drawing() {
    let file = synth::macbinary(b"FreeHand11 notes", b"plain text");
    assert!(!is_freehand(&file));
    assert_eq!(message(&file), "not a FreeHand file");
    assert!(is_freehand(&synth::macbinary(b"Drawing", b"FreeHand11")), "the product text of the data fork still counts");

    // The name does not count either when the rest of the header is invalid.
    let empty = synth::macbinary(b"FreeHand11 notes", b"");
    let mut damaged = file;
    damaged[124] ^= 1;
    for (case, file) in [("an empty data fork", empty), ("a wrong checksum", damaged)] {
        assert!(!is_freehand(&file), "{case}");
        assert_eq!(message(&file), "not a FreeHand file", "{case}");
    }
}

#[test]
fn picture_tie_break_requires_complete_records_with_known_type_ids() {
    for version in 8..=11 {
        let mut file = synth::demo_at(version);
        assert!(has_drawing_structure(&file));
        assert!(may_be_drawing(&file));
        for cut in 0..file.len() {
            assert!(!has_drawing_structure(&file[..cut]), "FH{version} cut at {cut}");
            if cut >= 4 {
                assert!(may_be_drawing(&file[..cut]), "FH{version} prefix of {cut} bytes");
            }
        }
        let end = file.len();
        file[end - 2..].copy_from_slice(&u16::MAX.to_be_bytes());
        assert!(!has_drawing_structure(&file));
        assert!(!may_be_drawing(&file));
    }
}

/// A list of more records than one chunk may have, as a longer file can hold.
#[test]
fn a_drawing_with_the_records_of_several_chunks_has_its_structure() {
    let count = u32::try_from(Limits::default().max_records + 1).unwrap();
    let mut after = b"\0\x01\0\0\0\x01MList\0".to_vec();
    after.extend(count.to_be_bytes());
    for _ in 0..count {
        after.extend(1u16.to_be_bytes());
    }
    let file = synth::envelope(9, &[0, 0], &after);
    assert!(has_drawing_structure(&file));
    assert!(may_be_drawing(&file[..file.len() - 2]) && !has_drawing_structure(&file[..file.len() - 2]));
    let refused = "the FreeHand file claims more records than can be read";
    assert_eq!(message(&file), refused);
    let two = read(&file, Limits::default().for_chunks(2)).unwrap_err().to_string();
    assert_ne!(two, refused, "two chunks may have them");
}

#[test]
fn incomplete_wrapped_drawing_and_invalid_dictionary_are_distinct() {
    let drawing = synth::demo();
    let mut wrapped = vec![0x1c, 8, 10, 0x80, 4];
    wrapped.extend(u32::try_from(drawing.len()).unwrap().to_be_bytes());
    wrapped.extend(&drawing);
    for cut in 13..wrapped.len() {
        assert!(may_be_drawing(&wrapped[..cut]));
        assert!(!has_drawing_structure(&wrapped[..cut]));
    }
    assert!(has_drawing_structure(&wrapped));
    for dict in [&[0, 0][..], &[0xff, 0xff], &[0, 1, 0, 0, 0, 1, b'X', 0, 0, 0, 0, 0]] {
        assert!(!may_be_drawing(&synth::envelope(9, &[1, 2], dict)));
    }
    let mut dict = vec![0, 1, 0, 0, 0, 1];
    dict.resize(6 + Limits::default().max_string, b'X');
    let bytes = synth::envelope(9, &[1, 2], &dict);
    assert!(may_be_drawing(&bytes[..bytes.len() - 1]));
    assert!(!may_be_drawing(&bytes));
}

#[test]
fn structural_damage_is_a_short_error() {
    assert_eq!(message(&b"AGD4\x00\x00\x00\x00\x00\x00\x00\x64junk"[..]), "the FreeHand file's data block runs past the end of the file");

    let mut damaged = b"AGD4\x00\x00\x00\x00".to_vec();
    let payload = b"this is not zlib";
    damaged.extend(u32::try_from(12 + payload.len()).unwrap_or(0).to_be_bytes());
    damaged.extend(payload);
    assert_eq!(message(&damaged), "the FreeHand file's compressed data is damaged");

    let whole = synth::envelope(9, &[0u8; 64], &[0, 0, 0, 0]);
    let data_len = u32::from_be_bytes(whole.get(8..12).and_then(|b| b.try_into().ok()).unwrap_or([0; 4]));
    let payload = usize::try_from(data_len).unwrap_or(12).saturating_sub(12);
    let mut torn = whole;
    let keep = 12 + payload / 2;
    torn.truncate(keep.max(14));
    let new_len = u32::try_from(torn.len()).unwrap_or(0);
    if let Some(slot) = torn.get_mut(8..12) {
        slot.copy_from_slice(&new_len.to_be_bytes());
    }
    assert_eq!(message(&torn), "the FreeHand file is cut off in its compressed data");

    assert_eq!(message(&synth::envelope(9, &[0, 0], &[0x00, 0x01])), "the FreeHand file is cut off in the dictionary");

    let mut dict = vec![0, 1, 0, 0, 0, 1];
    dict.extend(b"MName\0");
    assert_eq!(message(&synth::envelope(9, &[0], &dict)), "the FreeHand file is cut off in the record list");

    let mut listed = dict.clone();
    listed.extend(1u32.to_be_bytes());
    listed.extend(1u16.to_be_bytes());
    assert_eq!(message(&synth::envelope(9, &[0x00], &listed)), "the FreeHand file is cut off in a record");

    let mut huge = vec![0, 0, 0, 0];
    huge.extend(0x8000_0000u32.to_be_bytes());
    assert_eq!(message(&synth::envelope(9, &[0], &huge)), "the FreeHand file claims more records than can be read");

    assert_eq!(message(&synth::envelope(9, &[0], &[0xFF, 0xFF, 0x00, 0x00])), "the FreeHand file claims a dictionary larger than can be read");

    // An MList that claims 65535 entries and then stops.
    let mut names = vec![0, 1, 0, 0, 0, 1];
    names.extend(b"MList\0");
    names.extend(1u32.to_be_bytes());
    names.extend(1u16.to_be_bytes());
    let mut body = Vec::new();
    body.extend(65535u16.to_be_bytes());
    body.extend(65535u16.to_be_bytes());
    body.extend([0u8; 8]);
    assert_eq!(message(&synth::envelope(9, &body, &names)), "the FreeHand file claims more list entries than can be read");

    // A path that claims 65535 nodes.
    let mut names = vec![0, 1, 0, 0, 0, 1];
    names.extend(b"Path\0");
    names.extend(1u32.to_be_bytes());
    names.extend(1u16.to_be_bytes());
    let mut body = Vec::new();
    body.extend(65535u16.to_be_bytes());
    body.extend(0u16.to_be_bytes());
    body.extend(0u16.to_be_bytes());
    body.extend([0u8; 4]);
    body.extend([0u8; 9]);
    body.push(0);
    body.extend(65535u16.to_be_bytes());
    assert_eq!(message(&synth::envelope(9, &body, &names)), "the FreeHand file claims more path nodes than can be read");

    // 0xFFFF id escape for id 0x1FF00, far past a one-record file.
    let mut names = vec![0, 1, 0, 0, 0, 1];
    names.extend(b"MList\0");
    names.extend(1u32.to_be_bytes());
    names.extend(1u16.to_be_bytes());
    let mut body = Vec::new();
    body.extend(1u16.to_be_bytes());
    body.extend(1u16.to_be_bytes());
    body.extend([0u8; 8]);
    body.extend([0xFF, 0xFF, 0x00, 0x00]);
    assert_eq!(message(&synth::envelope(9, &body, &names)), "a FreeHand record id points past the end of the file");

    for version in [8, 11] {
        let err = read(&synth::demo_at(version), Limits { max_decompressed: 32, max_stream: 32, ..Limits::default() }).unwrap_err().to_string();
        assert_eq!(err, "the FreeHand file decompresses past the safety limit", "v{version}");
    }

    // A short file cannot ask for the long stream that a large file may have.
    let bomb = synth::envelope(9, &[0; 200_000], &[0, 0, 0, 0]);
    assert_eq!(
        read(&bomb, Limits { max_decompressed: 1_000, ..Limits::default() }).unwrap_err().to_string(),
        "the FreeHand file decompresses past the safety limit"
    );

    let err = read(&synth::compound_children(8, 4), Limits { max_entries: 4, ..Limits::default() }).unwrap_err().to_string();
    assert_eq!(err, "the FreeHand file claims more list entries than can be read");

    let err = read(&synth::demo(), Limits { max_input: 8, ..Limits::default() }).unwrap_err().to_string();
    assert_eq!(err, "the FreeHand file is larger than can be read");
}

#[test]
fn a_hidden_layer_keeps_its_path_and_stays_hidden() {
    let doc = read(&synth::hidden_layer(), Limits::default()).expect("hidden");
    assert_eq!(doc.layers.len(), 2);
    let hidden = doc.layers.iter().find(|l| l.name == "Guides").expect("guides");
    assert!(!hidden.visible && !hidden.locked);
    assert!(hidden.items.iter().any(|i| matches!(i, Item::Path(_))), "hidden layer keeps its path");
    let shown = doc.layers.iter().find(|l| l.name == "Ink").expect("ink");
    assert!(shown.visible);
    assert!(shown.items.iter().any(|i| matches!(i, Item::Path(_))));
    assert!(doc.warnings.iter().all(|w| !w.contains("left empty")), "{:?}", doc.warnings);
}

#[test]
fn a_content_fill_clips_the_referenced_drawing() {
    let bytes = synth::content_fill();
    let reference = read(&bytes, Limits::default()).expect("content");
    let segments = count_cubics(&reference.layers[0].items);
    let doc = read(&bytes, Limits { max_geometry: segments, ..Limits::default() }).expect("the clip fits without a duplicate");
    assert!(doc.warnings.iter().all(|w| !w.contains("content fills")), "{:?}", doc.warnings);
    let layer = doc.layers.first().expect("layer");
    let Item::ClipGroup { clip, children } = layer.items.first().expect("clip") else {
        panic!("expected a clip group, got {:?}", layer.items);
    };
    assert!(matches!(clip.fill, Fill::None));
    assert!(has_path(children), "content art is inside the clip");
}

fn has_path(items: &[Item]) -> bool {
    items.iter().any(|item| match item {
        Item::Path(_) => true,
        Item::Group(kids) | Item::ClipGroup { children: kids, .. } => has_path(kids),
        Item::Blend { ends, .. } => has_path(&ends[..]),
        Item::Compound(_) | Item::Text(_) | Item::Image(_) => false,
    })
}

#[test]
fn an_empty_group_is_kept_and_a_content_fill_is_only_noted_when_present() {
    let doc = read(&synth::empty_group_and_content_fill(), Limits::default()).expect("file");
    let layer = doc.layers.first().expect("layer");
    assert_eq!(count_groups(&layer.items), 1, "the empty group stays; the content drawing is a fill, not a child");
    let Item::Group(kids) = layer.items.first().expect("group") else { panic!("group") };
    assert!(kids.is_empty());
    let Item::Path(path) = layer.items.get(1).expect("path") else { panic!("path") };
    assert!(matches!(path.fill, Fill::Solid(_)), "the solid fill is the paint; a zero contents id adds nothing");
    assert!(doc.warnings.iter().any(|w| w.contains("content fills")), "{:?}", doc.warnings);
}

#[test]
fn deep_groups_a_cycle_and_a_symbol_cycle_stop() {
    // A 1 MB stack, whatever stack the runner gives this test.
    let thread = std::thread::Builder::new().stack_size(1 << 20).spawn(|| read(&synth::nested_groups(200), Limits::default()));
    let deep = thread.expect("thread").join().expect("no panic").expect("deep");
    let deep_items = &deep.layers.first().expect("layer").items;
    assert!(group_depth(deep_items) <= Limits::default().max_depth);
    assert!(deep.warnings.iter().any(|w| w.contains("deeply nested")), "{:?}", deep.warnings);

    let cycle = read(&synth::cyclic_groups(), Limits::default()).expect("cycle");
    let cycle_items = &cycle.layers.first().expect("layer").items;
    assert!(count_groups(cycle_items) >= 1);
    assert!(cycle.warnings.iter().any(|w| w.contains("cyclic")), "{:?}", cycle.warnings);

    let symbol = read(&synth::cyclic_symbol(), Limits::default()).expect("symbol");
    assert!(symbol.warnings.iter().any(|w| w.contains("cyclic")), "{:?}", symbol.warnings);
}

/// Group `A_k` points at `List[A_{k-1}, A_{k-1}]` for k = 1..=63, with one path at the bottom.
/// That is about 130 records and about 2^63 visits if each shared record is walked again.
/// The work budget is `Limits::max_items` (tightened here so the bounded tree stays small).
#[test]
fn shared_records_sixty_three_deep_stop_at_the_work_budget() {
    let small = read(&synth::shared_groups(2), Limits::default()).expect("two levels");
    let small_layer = small.layers.first().expect("layer");
    assert_eq!(count_paths(&small_layer.items), 4, "each list names its child twice");
    assert!(small.warnings.iter().all(|w| !w.contains("more objects")), "{:?}", small.warnings);

    let limits = Limits { max_items: 4_096, ..Limits::default() };
    let err = read(&synth::shared_groups(63), limits).expect_err("shared groups exceed the work budget");
    assert_eq!(err.to_string(), "the FreeHand file claims more objects than can be read");
}

/// Four closed 4-node paths are 16 cubics. The same shape with thousands of paths is over the
/// geometry budget and must fail before those cubics exist. Each path stays a handful of points.
#[test]
fn many_modest_paths_stop_at_the_geometry_budget() {
    let modest = read(&synth::many_paths(4, 4), Limits { max_geometry: 16, ..Limits::default() }).expect("four paths fit");
    let modest_layer = modest.layers.first().expect("layer");
    assert_eq!(count_paths(&modest_layer.items), 4);
    assert_eq!(count_cubics(&modest_layer.items), 16, "built cubics stay on the budget");

    let limits = Limits { max_geometry: 256, ..Limits::default() };
    let err = read(&synth::many_paths(4_000, 8), limits).expect_err("4_000 modest paths over the geometry budget");
    assert_eq!(err.to_string(), "the FreeHand file claims more path geometry than can be read");
}

/// A compound path builds one cubic list per child. Children have to spend the object budget and
/// the geometry budget. A short child list still opens; a long one fails on whichever cap is tight.
#[test]
fn compound_children_stop_at_the_work_and_geometry_budgets() {
    let small = read(&synth::compound_children(3, 4), Limits::default()).expect("three children");
    let Item::Compound(path) = small.layers.first().expect("layer").items.first().expect("compound") else {
        panic!("compound path");
    };
    assert_eq!(path.subpaths.len(), 3);
    assert_eq!(path_cubics(path), 12);

    // The child list itself fits in `max_items` (the parser counts each id once). Naming the
    // compound twice walks those children again, and that second walk passes the object budget.
    let work = Limits { max_items: 4_096, ..Limits::default() };
    let err = read(&synth::repeated_compound(3_000, 8, 2), work).expect_err("compound children over the work budget");
    assert_eq!(err.to_string(), "the FreeHand file claims more objects than can be read");

    let geometry = Limits { max_geometry: 40, ..Limits::default() };
    let err = read(&synth::compound_children(4_000, 8), geometry).expect_err("compound children over the geometry budget");
    assert_eq!(err.to_string(), "the FreeHand file claims more path geometry than can be read");

    // Under the cap, the cubics that were kept are within it.
    let kept = read(&synth::compound_children(3, 4), geometry).expect("three children fit in 40");
    let n = kept.layers.iter().map(|layer| count_cubics(&layer.items)).sum::<usize>();
    assert!(n <= geometry.max_geometry && n == 12, "built {n} cubics");
}

/// One graphic style whose attribute list names that style twice. The red fill is kept, and the
/// second edge does not walk the style again.
#[test]
fn a_style_referenced_twice_is_applied_once() {
    let doc = read(&synth::doubled_style(), Limits::default()).expect("doubled style");
    assert!(doc.warnings.iter().all(|w| !w.contains("deeply nested")), "{:?}", doc.warnings);
    let layer = doc.layers.first().expect("layer");
    let mut items = Vec::new();
    flat(&layer.items, &mut items);
    let Some(Item::Path(path)) = items.iter().find(|item| matches!(item, Item::Path(_))) else { panic!("path") };
    let Fill::Solid(fill) = &path.fill else { panic!("fill {:?}", path.fill) };
    assert!(near(fill.r, 1.0) && near(fill.g, 0.0) && near(fill.b, 0.0));
}

/// A list of zero ids, named by several groups. The parser counts the list once. Each group
/// walks it again, and those zeros have to spend the object budget or the walk is free.
#[test]
fn repeated_zero_id_lists_spend_the_work_budget() {
    let once = read(&synth::repeated_zero_list(40, 1), Limits { max_items: 100, ..Limits::default() }).expect("one group of zeros fits");
    let once_layer = once.layers.first().expect("layer");
    assert!(matches!(once_layer.items.as_slice(), [Item::Group(kids)] if kids.is_empty()));
    assert!(!once.warnings.iter().any(|w| w.contains("more objects")), "{:?}", once.warnings);

    let limits = Limits { max_items: 100, ..Limits::default() };
    let err = read(&synth::repeated_zero_list(40, 8), limits).expect_err("eight walks of the zero list pass the budget");
    assert_eq!(err.to_string(), "the FreeHand file claims more objects than can be read");
}

/// One paragraph, named several times. Each instance spends from the text budget
/// before it is materialized. A spent budget keeps earlier runs.
#[test]
fn repeated_paragraphs_stop_at_the_text_budget() {
    let text = "a".repeat(400);
    let paras = 6u32;
    let bytes = synth::repeated_paragraph(&text, paras);
    let full = read(&bytes, Limits::default()).expect("text");
    let shown = text_of(&full);
    let want = std::iter::repeat_n(text.clone(), usize::try_from(paras).unwrap_or(0)).collect::<Vec<_>>().join("\n");
    assert_eq!(shown, want);
    assert!(full.warnings.iter().all(|w| !w.contains("text expansion")), "{:?}", full.warnings);

    let stream = raw_stream_len(&bytes);
    assert!(stream > text.len().saturating_mul(2), "the first paragraph has to fit in the stream budget");
    assert!(stream < text.len().saturating_mul(2).saturating_mul(usize::try_from(paras).unwrap_or(0)), "later copies have to pass it");
    let tight = Limits { max_decompressed: stream, ..Limits::default() };
    let doc = read(&bytes, tight).expect("bounded text still opens");
    let kept = text_of(&doc);
    assert!(kept.starts_with(&text), "runs already produced stay: {kept:?}");
    assert!(kept.len() < want.len(), "later copies were not taken: {kept:?}");
    assert_eq!(doc.warnings.iter().filter(|w| w.contains("text expansion exceeded the safety limit")).count(), 1, "{:?}", doc.warnings);
}

fn text_of(doc: &crate::Document) -> String {
    let mut out = String::new();
    fn walk(items: &[Item], out: &mut String) {
        for item in items {
            match item {
                Item::Text(text) => {
                    for run in &text.runs {
                        out.push_str(&run.text);
                    }
                }
                Item::Group(kids) | Item::ClipGroup { children: kids, .. } => walk(kids, out),
                Item::Blend { ends, .. } => walk(&ends[..], out),
                Item::Path(_) | Item::Compound(_) | Item::Image(_) => {}
            }
        }
    }
    for layer in &doc.layers {
        walk(&layer.items, &mut out);
    }
    out
}

/// The triangle is stored after the letter placement, so it only comes back right when the
/// reader took the whole placement record.
#[test]
fn text_on_a_path_opens_with_the_art_stored_after_it() {
    for version in 8..=11u8 {
        let doc = read(&synth::text_on_path("Curved", version), Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
        assert_eq!(text_of(&doc), "Curved", "v{version}");
        let paths: Vec<_> = doc.layers.iter().flat_map(|layer| &layer.items).filter(|item| matches!(item, Item::Path(_))).collect();
        let [Item::Path(triangle)] = paths.as_slice() else { panic!("v{version}: {paths:?}") };
        let start = triangle.subpaths[0].start;
        assert!(near(start[0], 0.0) && near(start[1], 200.0), "v{version}: {start:?}");
        assert!(doc.warnings.iter().any(|w| w.starts_with("text on a path was laid out again")), "v{version}: {:?}", doc.warnings);
        assert!(!doc.warnings.iter().any(|w| w.starts_with("text whose path could not be read")), "v{version}: {:?}", doc.warnings);
    }
}

fn only_text(doc: &crate::Document) -> &Text {
    let mut texts = doc.layers.iter().flat_map(|layer| &layer.items).filter_map(|item| match item {
        Item::Text(text) => Some(text),
        _ => None,
    });
    let text = texts.next().expect("a text");
    assert!(texts.next().is_none(), "one text");
    text
}

/// The path runs from (20, 50) to (120, 50) up from the bottom of a 200 point page, and the text's
/// transform moves it by (30, 40).
#[test]
fn text_on_a_path_follows_its_path_through_its_own_transform() {
    for version in 8..=11u8 {
        let doc = read(&synth::text_on_path("Curved", version), Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
        let text = only_text(&doc);
        assert!(near(text.x, 50.0) && near(text.y, 110.0), "v{version}: {} {}", text.x, text.y);
        let line = text.path.as_ref().unwrap_or_else(|| panic!("v{version}: no path"));
        assert!(!line.closed && line.start == [0.0, 0.0], "v{version}: {line:?}");
        let [.., end] = line.cubics.last().expect("a segment");
        assert!(near(end[0], 100.0) && near(end[1], 0.0), "v{version}: {end:?}");
        assert_eq!(text.axes, [1.0, 0.0, 0.0, 1.0], "v{version}");
    }
}

#[test]
fn text_that_lost_its_path_stays_on_the_page_with_a_warning() {
    let doc = read(&synth::text_off_its_path("Curved"), Limits::default()).expect("opens");
    let text = only_text(&doc);
    assert_eq!(text_of(&doc), "Curved");
    assert!(text.path.is_none());
    let page = doc.pages[0];
    assert!(text.x >= page.x && text.x < page.x + page.width && text.y > page.y && text.y < page.y + page.height, "{} {}", text.x, text.y);
    let lost = |w: &&String| w.starts_with("text whose path could not be read");
    assert_eq!(doc.warnings.iter().filter(lost).count(), 1, "{:?}", doc.warnings);
    assert!(!doc.warnings.iter().any(|w| w.starts_with("text on a path was laid out again")), "{:?}", doc.warnings);
}

#[test]
fn text_in_a_box_drawn_around_its_one_line_stands_on_its_stored_baseline() {
    for version in 8..=11 {
        let doc = read(&synth::one_line_box("One line", 9, version), Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
        let text = only_text(&doc);
        assert_eq!([text.x, text.y, text.width, text.height], [100.0, 100.0, 58.0, 21.0], "v{version}");
        assert_eq!(text.baseline, Some([0.0, 16.0]), "v{version}");
    }
    // The stored line ends before the text does, so the box hides the rest of it.
    let doc = read(&synth::one_line_box("One line", 3, 9), Limits::default()).expect("opens");
    let text = only_text(&doc);
    assert_eq!([text.x, text.y, text.width, text.height], [100.0, 100.0, 58.0, 21.0]);
    assert_eq!(text.baseline, None);
}

fn run_texts(text: &Text) -> Vec<&str> {
    text.runs.iter().map(|run| run.text.as_str()).collect()
}

/// The square is stored at (100, 200), and its group moves it to the baseline at the start of the
/// shape.
#[test]
fn shapes_in_a_line_of_text_stand_in_for_their_letters() {
    for (version, on_path) in (8..=11u8).flat_map(|version| [(version, false), (version, true)]) {
        let doc = read(&synth::shapes_in_text(version, on_path, ShapeDamage::None), Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
        let text = only_text(&doc);
        assert_eq!(text.path.is_some(), on_path, "v{version}");
        assert_eq!(run_texts(text), ["\u{FFFC}", "\u{FFFC}", "-12"], "v{version}");
        let shapes: Vec<_> = text.runs.iter().map(|run| run.shape.as_deref()).collect();
        let [Some(first), Some(second), None] = shapes.as_slice() else { panic!("v{version}: {shapes:?}") };
        for shape in [first, second] {
            assert_eq!((shape.width, shape.height), (32.0, 40.0), "v{version}");
            let mut art = Vec::new();
            flat(&shape.items, &mut art);
            let [Item::Group(_), Item::Path(square)] = art.as_slice() else { panic!("v{version}: {art:?}") };
            let points: Vec<_> = square.subpaths.iter().flat_map(|sub| sub.cubics.iter().map(|c| c[2])).collect();
            let far = |axis: usize, pick: fn(f64, f64) -> f64| points.iter().map(|p| p[axis]).reduce(pick).expect("points");
            let corners = [far(0, f64::min), far(1, f64::min), far(0, f64::max), far(1, f64::max)];
            assert!(corners.iter().zip([0.0, -30.0, 30.0, 0.0]).all(|(a, b)| near(*a, b)), "v{version}: {corners:?}");
            assert!(matches!(square.fill, Fill::Solid(c) if near(c.r, 1.0) && near(c.g, 0.0)), "v{version}: {:?}", square.fill);
        }
        assert!(!doc.warnings.iter().any(|w| w.starts_with("shapes in a line of text")), "v{version}: {:?}", doc.warnings);
    }
}

#[test]
fn a_damaged_shape_in_text_is_left_out_with_one_warning() {
    use ShapeDamage as D;
    let unreadable = "shapes in a line of text that are missing, empty or damaged were left out (1)";
    let holds_text = "shapes in a line of text that hold text of their own were left out (1)";
    for (damage, warning) in [
        (D::NoProperty, unreadable),
        (D::WrongHolder, unreadable),
        (D::WrongGroup, unreadable),
        (D::NoHeight, unreadable),
        (D::NoWidth, unreadable),
        (D::NoArt, unreadable),
        (D::HoldsText, holds_text),
    ] {
        for on_path in [false, true] {
            let doc = read(&synth::shapes_in_text(9, on_path, damage), Limits::default()).unwrap_or_else(|e| panic!("{damage:?}: {e}"));
            assert_eq!(run_texts(only_text(&doc)), ["\u{FFFC}", "-12"], "{damage:?}");
            let warnings: Vec<_> = doc.warnings.iter().filter(|w| w.starts_with("shapes in a line of text")).collect();
            assert_eq!(warnings, [warning], "{damage:?}");
        }
    }
}

/// The triangle is stored after the image, so it only comes back right when the reader took the
/// whole image record.
#[test]
fn a_placed_image_keeps_its_file_and_its_place_in_every_version() {
    let file: Vec<u8> = (0..=99).collect();
    for version in 8..=11u8 {
        let doc = read(&synth::placed_image(&file, version), Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
        assert!(doc.warnings.is_empty(), "v{version}: {:?}", doc.warnings);
        let [Item::Image(image), Item::Group(kids), Item::Path(triangle)] = doc.layers[0].items.as_slice() else {
            panic!("v{version}: {:?}", doc.layers)
        };
        let ImageFile::Stored(joined) = &image.file else { panic!("v{version}: {:?}", image.file) };
        assert_eq!(**joined, *file, "v{version}: the pieces are joined in the order of the list");
        let corners = |image: &Image| [image.origin, image.right, image.down];
        assert_eq!(corners(image), [[50.0, 170.0], [0.0, -40.0], [30.0, 0.0]], "v{version}");
        let [Item::Image(again)] = kids.as_slice() else { panic!("v{version}: {kids:?}") };
        assert_eq!(corners(again), [[110.0, 170.0], [0.0, -40.0], [30.0, 0.0]], "v{version}");
        assert_eq!([image.size, again.size], [[40.0, 30.0]; 2], "v{version}: the size before the turn");
        let ImageFile::Stored(again) = &again.file else { panic!("v{version}: {:?}", again.file) };
        assert!(std::sync::Arc::ptr_eq(joined, again), "v{version}: both share the file");
        assert_eq!(triangle.subpaths[0].start, [0.0, 200.0], "v{version}");
    }
}

/// The triangle is stored after the records that name the file, so it only comes back right when the
/// reader took each of them whole.
#[test]
fn a_linked_image_names_its_file_and_keeps_its_place_in_every_version() {
    for version in 8..=11u8 {
        let bytes = synth::linked_image("logo.tif", br"C:\art\logo.tif", version);
        let doc = read(&bytes, Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
        assert!(doc.warnings.is_empty(), "v{version}: {:?}", doc.warnings);
        let [Item::Image(image), Item::Group(kids), Item::Path(triangle)] = doc.layers[0].items.as_slice() else {
            panic!("v{version}: {:?}", doc.layers)
        };
        let [Item::Image(again)] = kids.as_slice() else { panic!("v{version}: {kids:?}") };
        for (image, x) in [(image, 50.0), (again, 110.0)] {
            assert_eq!([image.origin, image.right, image.down], [[x, 170.0], [0.0, -40.0], [30.0, 0.0]], "v{version}");
            let ImageFile::Linked(file) = &image.file else { panic!("v{version}: {:?}", image.file) };
            assert_eq!((file.name.as_str(), file.path.as_deref()), ("logo.tif", Some(r"C:\art\logo.tif")), "v{version}");
        }
        assert_eq!(triangle.subpaths[0].start, [0.0, 200.0], "v{version}");
    }
}

/// The name decides which file is looked for, so it never holds a folder, and a path that ends in
/// another name or cannot be read is not used.
#[test]
fn a_linked_image_keeps_only_a_plain_file_name_and_a_path_that_ends_in_it() {
    let linked = |name: &str, path: &[u8]| {
        let doc = read(&synth::linked_image(name, path, 9), Limits::default()).unwrap();
        match doc.layers[0].items.first() {
            Some(Item::Image(Image { file: ImageFile::Linked(file), .. })) => Some((file.name.clone(), file.path.clone())),
            _ => {
                assert_eq!(doc.warnings, ["placed images that name no file were left out (2)"], "{name:?}");
                None
            }
        }
    };
    let found = |name: &str, path: Option<&str>| Some((name.to_string(), path.map(str::to_string)));
    assert_eq!(linked("Logo.TIF", b"/art/logo.tif"), found("Logo.TIF", Some("/art/logo.tif")));
    assert_eq!(linked("logo.tif", b"Disk:art:logo.tif"), found("logo.tif", Some("Disk:art:logo.tif")));
    assert_eq!(linked("logo.tif", b"C:\\art\\other.tif"), found("logo.tif", None));
    assert_eq!(linked("logo.tif", b""), found("logo.tif", None));
    // The code page of the path is not known. The name is stored in Unicode.
    assert_eq!(linked("caf\u{e9}.tif", b"C:\\art\\caf\xe9.tif"), found("caf\u{e9}.tif", None));
    assert_eq!(linked(r"..\..\secret.tif", br"C:\art\secret.tif"), found("secret.tif", Some(r"C:\art\secret.tif")));
    for name in ["", "..", r"C:\art\", "a\nb.tif"] {
        assert_eq!(linked(name, b""), None, "{name:?}");
    }
}

#[test]
fn a_placed_image_says_whether_its_white_is_see_through() {
    for version in 8..=11u8 {
        for transparent in [false, true] {
            let file = synth::placed_image_with(&[1, 2, 3], version, transparent);
            let doc = read(&file, Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
            let [Item::Image(image), Item::Group(_), Item::Path(_)] = doc.layers[0].items.as_slice() else { panic!("v{version}: {:?}", doc.layers) };
            assert_eq!(image.transparent, transparent, "v{version}");
        }
    }
}

/// The triangle is stored after the tile fill, so it only comes back right when the reader took the
/// whole record.
#[test]
fn a_tile_fill_keeps_its_art_and_its_place_in_every_version() {
    let tiling = synth::Tiling { matrix: [2.0, 2.0, 5.0, 6.0], scale: [0.5, 1.0], offset: [10.0, 0.0], ..Default::default() };
    for version in 8..=11u8 {
        for unknown in [[0, 0], [1, 0], [0, 1]] {
            let what = format!("v{version} {unknown:?}");
            let bytes = synth::tile_fill(synth::Tiling { unknown, ..tiling }, version);
            let doc = read(&bytes, Limits::default()).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(doc.warnings.len(), usize::from(unknown != [0, 0]), "{what}: {:?}", doc.warnings);
            let [Item::Path(filled), Item::Path(triangle)] = doc.layers[0].items.as_slice() else { panic!("{what}: {:?}", doc.layers) };
            assert_eq!(triangle.subpaths[0].start, [1.0, 78.0], "{what}");
            let Fill::Tile { tile, xf } = &filled.fill else { panic!("{what}: {:?}", filled.fill) };
            assert_eq!(tile.bounds, [10.0, -40.0, 20.0, -20.0], "{what}");
            assert_eq!(count_paths(&tile.items), 2, "{what}");
            // The upper left corner is 20 up in the tile. It goes to (10, 20), then to (25, 46) on
            // the page, which is 80 high.
            assert_eq!(*xf, [1.0, 0.0, 0.0, 2.0, 25.0, 34.0], "{what}");
        }
    }
}

/// A data list counts its pieces in 16 bits, so a file of 65,536 pieces of 32 bytes takes longer ones.
#[test]
fn a_synthetic_drawing_keeps_a_placed_file_of_more_pieces_than_a_list_can_count() {
    for size in [32 * 65_535, 32 * 65_535 + 1, 32 * 65_536] {
        let file: Vec<u8> = (0..=250).cycle().take(size).collect();
        let doc = read(&synth::placed_image(&file, 8), Limits::default()).unwrap_or_else(|e| panic!("{size}: {e}"));
        let [Item::Image(image), Item::Group(_), Item::Path(_)] = doc.layers[0].items.as_slice() else {
            panic!("{size}: {} items, {:?}", doc.layers[0].items.len(), doc.warnings)
        };
        let ImageFile::Stored(joined) = &image.file else { panic!("{size}: a stored file") };
        assert!(**joined == file, "{size}: {} bytes came back", joined.len());
    }
}

/// The drawing is the same wherever its records are in the file: with plain ids, with ids past
/// 0xFF00 and with ids past 0x1FF00.
#[test]
fn a_drawing_with_many_records_reads_its_far_ids() {
    for (filler, version) in [(0, 8), (0, 9), (0, 10), (0, 11), (65_300, 8), (65_300, 9), (65_300, 10), (65_300, 11), (131_000, 9), (131_000, 10)] {
        let doc = read(&synth::far_ids(filler, version), Limits::default()).unwrap_or_else(|e| panic!("{filler} v{version}: {e}"));
        assert!(doc.warnings.is_empty(), "{filler} v{version}: {:?}", doc.warnings);
        let [Item::Compound(path)] = doc.layers[0].items.as_slice() else { panic!("{filler} v{version}: {:?}", doc.layers) };
        let starts: Vec<_> = path.subpaths.iter().map(|sub| sub.start).collect();
        assert_eq!(starts, [[10.0, 90.0], [50.0, 50.0]], "{filler} v{version}: the nested compound path keeps its square");
        let Fill::Solid(color) = path.fill else { panic!("{filler} v{version}: {:?}", path.fill) };
        assert_eq!([color.r, color.g, color.b], [1.0, 0.0, 0.0], "{filler} v{version}");
    }
}

/// The triangle is stored after the blend, so it only comes back right when the reader took the
/// whole blend record.
#[test]
fn a_blend_of_groups_opens_with_the_art_stored_after_it() {
    for version in 8..=11u8 {
        let doc = read(&synth::blend_of_groups(version), Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
        let start = |item: &Item| match item {
            Item::Path(path) => path.subpaths[0].start,
            other => panic!("v{version}: {other:?}"),
        };
        let [Item::Blend { ends, steps: 3 }, triangle] = doc.layers[0].items.as_slice() else { panic!("v{version}: {:?}", doc.layers) };
        let [Item::Group(first), Item::Group(second)] = &**ends else { panic!("v{version}: {ends:?}") };
        let starts = |items: &[Item]| items.iter().map(start).collect::<Vec<_>>();
        assert_eq!(starts(first), [[10.0, 80.0], [10.0, 60.0]], "v{version}");
        assert_eq!(starts(second), [[100.0, 80.0], [100.0, 60.0]], "v{version}");
        assert_eq!(start(triangle), [0.0, 100.0], "v{version}");
        assert!(doc.warnings.is_empty(), "v{version}: {:?}", doc.warnings);
    }
}

/// The triangle is stored after the envelope, so it only comes back right when the reader took the
/// whole envelope record.
#[test]
fn art_in_a_perspective_envelope_fills_its_corners() {
    for version in 8..=11u8 {
        let doc = read(&synth::perspective_envelope(version), Limits::default()).unwrap_or_else(|e| panic!("v{version}: {e}"));
        let [Item::Group(squares), Item::Path(triangle)] = doc.layers[0].items.as_slice() else { panic!("v{version}: {:?}", doc.layers) };
        let corners: Vec<[[f64; 2]; 4]> = squares
            .iter()
            .map(|item| {
                let Item::Path(path) = item else { panic!("v{version}: {item:?}") };
                let sub = &path.subpaths[0];
                [sub.start, sub.cubics[0][2], sub.cubics[1][2], sub.cubics[2][2]]
            })
            .collect();
        let at =
            |found: [f64; 2], wanted: [f64; 2]| assert!(near(found[0], wanted[0]) && near(found[1], wanted[1]), "v{version}: {found:?} {wanted:?}");
        let [low, low_right, high, high_right] = corners.as_slice() else { panic!("v{version}: {corners:?}") };
        at(low[0], [50.0, 90.0]);
        at(low_right[1], [150.0, 70.0]);
        at(high_right[2], [150.0, 30.0]);
        at(high[3], [50.0, 10.0]);
        // The squares meet where the lines between opposite corners of the envelope cross.
        let middle = [50.0 + 200.0 / 3.0, 50.0];
        for corner in [low[2], low_right[3], high[1], high_right[0]] {
            at(corner, middle);
        }
        at(triangle.subpaths[0].start, [0.0, 100.0]);
        assert!(doc.warnings.is_empty(), "v{version}: {:?}", doc.warnings);
    }
}

#[test]
fn an_envelope_that_cannot_be_used_shows_its_art_where_it_was_drawn() {
    // Two sides of this outline cross.
    let crossed = [[50.0, 10.0], [150.0, 70.0], [150.0, 30.0], [50.0, 90.0]];
    let square = || ("Path", synth::perspective_test_square());
    let doc = read(&synth::in_perspective(&[square()], crossed, 9), Limits::default()).expect("a drawing");
    let [Item::Group(kids), Item::Path(_)] = doc.layers[0].items.as_slice() else { panic!("{:?}", doc.layers) };
    let [Item::Path(path)] = kids.as_slice() else { panic!("{kids:?}") };
    assert_eq!(path.subpaths[0].start, [5.0, 95.0]);
    assert_eq!(path.subpaths[0].cubics[1][2], [25.0, 75.0]);
    assert_eq!(doc.warnings, ["art was drawn without its perspective, because its envelope could not be used (1)"]);

    let doc = read(&synth::in_perspective(&[], crossed, 9), Limits::default()).expect("a drawing");
    assert!(matches!(doc.layers[0].items.as_slice(), [Item::Path(_)]), "{:?}", doc.layers);
    assert_eq!(doc.warnings, ["perspective envelopes without art were left out (1)"]);
}

#[test]
fn an_envelope_that_holds_itself_or_another_one_is_read_once() {
    let inner = [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
    let outer = [[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]];
    // Record 3 is a square, and record 4 an envelope around it. The outer envelope holds both.
    let art = [("Path", synth::perspective_test_square()), ("PerspectiveEnvelope", synth::perspective(0, 3, &inner, [0, 1, 2, 3]))];
    let doc = read(&synth::in_perspective(&art, outer, 9), Limits::default()).expect("a drawing");
    let [Item::Group(kids), Item::Path(_)] = doc.layers[0].items.as_slice() else { panic!("{:?}", doc.layers) };
    let [Item::Path(alone), Item::Path(nested)] = kids.as_slice() else { panic!("{kids:?}") };
    let end = |path: &Path| path.subpaths[0].cubics[1][2];
    // The inner envelope makes the square 100 pt wide, so it fills the outer one by itself.
    assert!(near(nested.subpaths[0].start[0], 50.0) && near(nested.subpaths[0].start[1], 90.0), "{nested:?}");
    assert!(near(end(nested)[0], 150.0) && near(end(nested)[1], 30.0), "{nested:?}");
    assert!(end(alone)[0] < 150.0, "{alone:?}");
    assert!(doc.warnings.is_empty(), "{:?}", doc.warnings);

    // Record 6 is the group the outer envelope holds, so this envelope holds its own group.
    let cycle = [("Path", synth::perspective_test_square()), ("PerspectiveEnvelope", synth::perspective(0, 6, &inner, [0, 1, 2, 3]))];
    let doc = read(&synth::in_perspective(&cycle, outer, 9), Limits::default()).expect("a drawing");
    let [Item::Group(kids), Item::Path(_)] = doc.layers[0].items.as_slice() else { panic!("{:?}", doc.layers) };
    assert!(matches!(kids.as_slice(), [Item::Path(_)]), "{kids:?}");
    assert!(doc.warnings.iter().any(|w| w.contains("cyclic")), "{:?}", doc.warnings);
}

/// The strokes of [`synth::arrow_lines`] in order. The unpainted triangle after them only comes back
/// right when the reader took the whole of each arrowhead record.
fn arrow_strokes(doc: &crate::Document, what: &str) -> Vec<Stroke> {
    let mut items = doc.layers[0].items.iter();
    let Some(Item::Path(triangle)) = items.next_back() else { panic!("{what}: {:?}", doc.layers) };
    assert_eq!((triangle.subpaths[0].start, &triangle.stroke), ([0.0, 100.0], &None), "{what}");
    let strokes: Vec<Stroke> = items
        .map(|item| match item {
            Item::Path(path) => path.stroke.clone().unwrap_or_else(|| panic!("{what}: a path without its stroke")),
            other => panic!("{what}: {other:?}"),
        })
        .collect();
    assert_eq!(strokes.len(), 5, "{what}");
    strokes
}

#[test]
fn strokes_keep_the_arrowhead_of_each_end() {
    // The older kind stores the same shape twelve times larger.
    for (kind, size) in [(5, 1.0), (1, 12.0)] {
        let art = [[-0.25, 0.5], [1.0, 0.0], [-0.25, -0.25]].map(|p| p.map(|v| v * size));
        for version in 8..=11u8 {
            let what = format!("kind {kind} v{version}");
            let doc = read(&synth::arrow_lines(kind, &art, version), Limits::default()).unwrap_or_else(|e| panic!("{what}: {e}"));
            let strokes = arrow_strokes(&doc, &what);
            let ends: Vec<_> = strokes.iter().map(|stroke| (stroke.start_arrow.is_some(), stroke.end_arrow.is_some())).collect();
            // Art without a point draws nothing, and a closed path has no ends.
            assert_eq!(ends, [(true, false), (false, true), (true, true), (false, false), (false, false)], "{what}");
            let head = strokes[0].start_arrow.as_ref().expect("a start");
            for other in [&strokes[1].end_arrow, &strokes[2].start_arrow, &strokes[2].end_arrow] {
                assert!(other.as_ref().is_some_and(|other| std::sync::Arc::ptr_eq(other, head)), "{what}: one record, one arrowhead");
            }
            // One unit is four line widths, and y runs down.
            let sides = head.outline.cubics.iter().map(|side| side[2]);
            let corners: Vec<[f64; 2]> = std::iter::once(head.outline.start).chain(sides).collect();
            let expected = [[-1.0, -2.0], [4.0, 0.0], [-1.0, 1.0], [-1.0, -2.0]];
            assert_eq!(corners.len(), expected.len(), "{what}: {corners:?}");
            assert!(corners.iter().zip(expected).all(|(got, want)| near(got[0], want[0]) && near(got[1], want[1])), "{what}: {corners:?}");
            assert!(head.outline.closed, "{what}");
            assert_eq!(
                doc.warnings,
                ["arrowheads were sized by the width of their line, and can be a little larger or smaller than in the drawing (4)"],
                "{what}"
            );
        }
    }
}

#[test]
fn arrowheads_that_are_not_filled_shapes_are_left_off_with_a_warning() {
    let art = [[-0.25, 0.5], [1.0, 0.0], [-0.25, -0.5]];
    for (kind, warning) in [
        (2, "arrowheads drawn as an outline were left off (4)"),
        (6, "arrowheads drawn as an outline were left off (4)"),
        (3, "arrowheads of an unknown kind were left off (4)"),
    ] {
        let what = format!("kind {kind}");
        let doc = read(&synth::arrow_lines(kind, &art, 9), Limits::default()).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(arrow_ends(&doc, &what), [(false, false); 5], "{what}");
        assert_eq!(doc.warnings, [warning], "{what}");
    }
}

/// Whether each stroke of [`arrow_strokes`] has an arrowhead at its start and at its end.
fn arrow_ends(doc: &crate::Document, what: &str) -> Vec<(bool, bool)> {
    arrow_strokes(doc, what).iter().map(|stroke| (stroke.start_arrow.is_some(), stroke.end_arrow.is_some())).collect()
}

/// The paths of the drawing have 14 nodes.
#[test]
fn arrowhead_art_does_not_spend_the_nodes_of_the_paths() {
    let limits = Limits { max_nodes: 14, ..Limits::default() };
    let art: Vec<[f64; 2]> = [[-0.25, 0.5], [1.0, 0.0], [-0.25, -0.5]].into_iter().cycle().take(15).collect();
    for version in 8..=11u8 {
        let what = format!("v{version}");
        let full = read(&synth::arrow_lines(5, &art[..14], version), limits).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(arrow_ends(&full, &what), [(true, false), (false, true), (true, true), (false, false), (false, false)], "{what}");
        let past = read(&synth::arrow_lines(5, &art, version), limits).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(arrow_ends(&past, &what), [(false, false); 5], "{what}");
        assert_eq!(past.warnings, ["arrowheads past the safety limit were left off (4)"], "{what}");
    }
}

/// A record counts its points in 16 bits, so art of 65,535 points has no room for one more.
#[test]
fn a_synthetic_arrowhead_of_as_many_points_as_a_record_can_count_opens() {
    let art = vec![[0.0, 0.0]; 65_535];
    for version in [8, 9] {
        let what = format!("v{version}");
        let doc = read(&synth::arrow_lines(5, &art, version), Limits::default()).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(arrow_ends(&doc, &what), [(false, false); 5], "{what}");
        assert_eq!(doc.warnings, ["arrowheads that are too large or have too many points were left off (4)"], "{what}");
    }
}

/// Path nodes have a limit of their own. A drawing can hold more of them than the reader may
/// visit objects.
#[test]
fn path_nodes_do_not_spend_the_object_budget() {
    let bytes = synth::many_paths(4, 32);
    let limits = Limits { max_nodes: 128, max_items: 64, ..Limits::default() };
    let doc = read(&bytes, limits).expect("128 nodes in four paths");
    assert_eq!(count_cubics(&doc.layers[0].items), 128);
    let err = read(&bytes, Limits { max_nodes: 127, ..limits }).expect_err("one node past the limit");
    assert_eq!(err.to_string(), "the FreeHand file claims more path nodes than can be read");
}

/// The square and the triangle have 7 nodes, and the outline of the envelope has 4 more.
#[test]
fn the_outline_of_an_envelope_does_not_spend_the_nodes_of_the_paths() {
    let corners = [[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]];
    for version in 8..=11u8 {
        let bytes = synth::in_perspective(&[("Path", synth::perspective_test_square())], corners, version);
        let limits = Limits { max_nodes: 7, ..Limits::default() };
        let doc = read(&bytes, limits).unwrap_or_else(|e| panic!("v{version}: {e}"));
        assert!(matches!(doc.layers[0].items.as_slice(), [Item::Group(_), Item::Path(_)]), "v{version}: {:?}", doc.layers);
        let err = read(&bytes, Limits { max_nodes: 6, ..limits }).expect_err("one node past the limit");
        assert_eq!(err.to_string(), "the FreeHand file claims more path nodes than can be read", "v{version}");
    }
}

#[test]
fn a_compound_path_that_names_itself_keeps_its_own_paths() {
    let doc = read(&synth::cyclic_compound(), Limits::default()).expect("a drawing");
    let [Item::Compound(path)] = doc.layers[0].items.as_slice() else { panic!("{:?}", doc.layers) };
    assert_eq!(path.subpaths.len(), 1);
    assert!(doc.warnings.iter().any(|w| w.contains("cyclic")), "{:?}", doc.warnings);
}

/// FreeHand 8 stores the record stream raw. Its length is the data block after the 12-byte header.
fn raw_stream_len(bytes: &[u8]) -> usize {
    let Some(head) = bytes.get(8..12) else { return 0 };
    let data_len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    usize::try_from(data_len).unwrap_or(0).saturating_sub(12)
}

#[test]
fn fuzz_seeds_have_complete_drawing_containers() {
    let seeds = synth::fuzz_seeds();
    for version in 8..=11 {
        assert!(seeds.iter().any(|(name, _)| *name == format!("demo-v{version}.fh")), "version {version}");
    }
    for (name, bytes) in seeds {
        assert!(has_drawing_structure(&bytes), "{name}");
    }
}

#[test]
fn an_unlimited_string_cap_still_respects_the_file_boundary() {
    let bytes = synth::demo();
    let normal = read(&bytes, Limits::default()).unwrap();
    let unlimited = Limits { max_string: usize::MAX, ..Limits::default() };
    assert_eq!(read(&bytes, unlimited).unwrap(), normal);
}
