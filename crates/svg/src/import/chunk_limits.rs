//! Tests that the import's limits hold for each chunk of an SVG ([`crate::chunks`]).

use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

use super::budget::{self, Cost, MAX_COPIED_STYLES, MAX_RULE_TESTS, MAX_SELECTOR_TESTS, MAX_WALKED, STYLE_COPIES};
use super::*;
use crate::chunks::{WRITTEN_COPIES, reading, with_at_least, with_chunks_of};

fn svg(body: &str) -> String {
    format!(r#"<svg xmlns="{SVG_NS}" width="10" height="10">{body}</svg>"#)
}

fn imported(svg: &str, max_nodes: usize) -> Result<Vec<String>, SvgError> {
    crate::import::import(svg, &ImportOptions::default(), max_nodes).map(|(_, warnings)| warnings)
}

#[test]
fn a_larger_drawing_may_expand_to_more_objects() {
    let rects = |count: usize| svg(&r#"<rect width="1" height="1"/>"#.repeat(count));
    assert!(matches!(imported(&rects(6), 5), Err(SvgError::TooLarge(5))));
    with_at_least(2, || {
        assert!(imported(&rects(6), 5).is_ok());
        assert!(matches!(imported(&rects(20), 5), Err(SvgError::TooLarge(10))));
    });
}

/// The art of other files that fits is looked for within the object limit of all the chunks.
#[test]
fn more_linked_art_fits_in_a_larger_drawing() {
    let cap = 10;
    let widths = |chunks: u64, large: usize| {
        let read = |path: &str| {
            let (id, width, count) = if path.ends_with("icon.svg") { ("icon", 6, 1) } else { ("large", 20, large) };
            let art = format!(r#"<g id="{id}">{}</g>"#, format!(r#"<rect width="{width}" height="8"/>"#).repeat(count));
            Some((svg(&art).into_bytes(), vectorcraft_doc::LinkInfo::new(path.to_string())))
        };
        let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
        let text = svg(r##"<use href="large.svg#large"/><use href="icon.svg#icon"/>"##);
        let (doc, warnings) = with_at_least(chunks, || crate::import::import(&text, &opts, cap)).unwrap();
        let mut widths = vec![];
        doc.walk(|n| {
            if n.appearance.has_drawn_fill() {
                widths.extend(n.path_data().and_then(|path| path.bounds()).map(|bounds| bounds.width().round() as i64));
            }
        });
        (widths, warnings.iter().filter(|w| w.contains("left out")).count())
    };
    let (icon, both) = (vec![6], [vec![20; cap + 1], vec![6]].concat());
    assert_eq!(widths(1, cap + 1), (icon.clone(), 1));
    assert_eq!(widths(2, cap + 1), (both, 0));
    assert_eq!(widths(2, 2 * cap + 1), (icon, 1));
}

#[test]
fn what_an_svg_may_cost_grows_with_its_chunks() {
    let limits = |chunks: u64| with_at_least(chunks, || reading("<svg/>", Cost::limits));
    let of = |chunks: u64| {
        let Cost { bytes, tests, rule_tests, converted, walked, searched, .. } = limits(chunks);
        [bytes, tests, rule_tests, converted, walked, searched]
    };
    let one = [MAX_COPIED_STYLES, MAX_SELECTOR_TESTS, MAX_RULE_TESTS, MAX_NODES as u64, MAX_WALKED, MAX_WALKED];
    assert_eq!((of(1), of(3)), (one, one.map(|limit| 3 * limit)));
    // What was spent on patterns, masks and the like is measured against the same limits.
    let converted = Cost { converted: MAX_NODES as u64 + 1, ..Cost::default() };
    let fits = |chunks: u64, free: u64| {
        with_at_least(chunks, || reading("<svg/>", || with_free(Some(free), None, || converted.conversions_within(None).map(|_| ()))))
    };
    assert!(matches!(fits(1, u64::MAX), Err(SvgError::TooLarge(MAX_NODES))));
    assert!(fits(2, u64::MAX).is_ok());
    assert!(matches!(fits(2, SPARE_MEMORY), Err(SvgError::NoMemory)));
    // What is in memory already needs no more of it.
    let image = || converted.conversions_after(converted, None).is_ok();
    assert!(with_at_least(2, || reading("<svg/>", || with_free(Some(SPARE_MEMORY), None, image))));
}

#[test]
fn copied_styles_past_one_chunk_need_the_memory_they_take() {
    let styles = Cost { bytes: MAX_COPIED_STYLES + 1, ..Cost::default() };
    let fits =
        |free: u64| with_at_least(2, || reading("<svg/>", || with_free(Some(SPARE_MEMORY + free), None, || styles.conversions_within(None).is_ok())));
    let needed = STYLE_COPIES * styles.bytes;
    assert_eq!((fits(needed), fits(needed - 1)), (true, false));
}

/// The elements written in an SVG don't count against it, however many there are. usvg reads them all.
#[test]
fn a_drawing_may_have_more_elements_than_one_chunk() {
    let many = svg(&"<g/>".repeat(MAX_SVG_ELEMENTS + 100));
    if reading(&many, budget::max_elements) <= many.matches('<').count() as u64 {
        eprintln!("skipped: this machine has no room for {MAX_SVG_ELEMENTS} elements");
        return;
    }
    let read = |free: u64| with_free(Some(free), None, || imported(&many, MAX_NODES));
    assert!(matches!(read(0), Err(SvgError::NoMemory)));
    let read = read(u64::MAX);
    assert!(read.is_ok(), "{read:?}");
}

/// A short SVG whose `<use>`s expand to more elements than its length explains is one chunk.
#[test]
fn a_short_drawing_that_expands_past_the_limit_is_refused() {
    let links: String = (1..=40).map(|i| format!(r##"<g id="g{i}"><use href="#g{0}"/><use href="#g{0}"/></g>"##, i - 1)).collect();
    let bomb = svg(&format!(r##"<defs><g id="g0"><rect width="1" height="1"/></g>{links}</defs><use href="#g40"/>"##));
    let err = with_free(Some(u64::MAX), None, || imported(&bomb, MAX_NODES)).unwrap_err();
    assert!(matches!(err, SvgError::TooLarge(MAX_SVG_ELEMENTS) | SvgError::TooLargeForMemory(..)), "{err:?}");
}

#[test]
fn an_svg_may_have_more_ruler_guides_in_more_chunks() {
    let guides = r#"<v:guide orientation="vertical" position="1"/>"#.repeat(10_001);
    let settings = svg(&format!(r#"<metadata><v:settings xmlns:v="{}">{guides}</v:settings></metadata>"#, crate::EDITING_NS));
    let left_out = |chunks: u64| {
        let warnings = with_at_least(chunks, || imported(&settings, MAX_NODES)).unwrap();
        warnings.iter().filter(|w| w.contains("additional guides")).count()
    };
    assert_eq!((left_out(1), left_out(2)), (1, 0));
}

/// The objects that a linked file shows count toward the limit of the drawing with that file's chunks.
#[test]
fn a_long_linked_file_may_expand_to_more_objects() {
    let sheet = svg(&format!(r#"<g id="art">{}</g>"#, r#"<rect width="1" height="1"/>"#.repeat(6)));
    let read = |path: &str| Some((sheet.clone().into_bytes(), vectorcraft_doc::LinkInfo::new(path.to_string())));
    let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
    let short = svg(r##"<use href="s.svg#art"/>"##);
    let objects = |chunk: usize| {
        let read = || {
            crate::import::import(&short, &opts, 5).map(|(doc, _)| {
                let mut paths = 0;
                doc.walk(|n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
                paths
            })
        };
        with_free(Some(u64::MAX), None, || with_chunks_of(chunk as u64, u64::MAX, read))
    };
    assert!(sheet.len() > short.len());
    assert!(matches!(objects(short.len()), Ok(6)));
    assert!(!matches!(objects(usize::MAX), Ok(6)), "one chunk");
}

#[test]
fn an_import_retried_without_linked_art_loses_its_chunks() {
    use std::sync::Mutex;

    let rect = r#"<rect width="1" height="1"/>"#;
    let sheet = svg(&format!(r#"<g id="art">{}</g>"#, rect.repeat(32)));
    let main = svg(&format!(r##"{rect}<use href="sheet.svg#art"/><image href="probe.png" width="1" height="1"/>"##));
    let limits = Mutex::new(vec![]);
    let read = |path: &str| {
        if path.ends_with("sheet.svg") {
            Some((sheet.clone().into_bytes(), vectorcraft_doc::LinkInfo::new(path)))
        } else {
            assert!(path.ends_with("probe.png"), "{path}");
            limits.lock().unwrap().push(crate::chunks::most(1));
            None
        }
    };
    let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
    let (doc, _) =
        with_free(Some(u64::MAX), None, || with_chunks_of(main.len().max(sheet.len()) as u64, u64::MAX, || crate::import::import(&main, &opts, 5)))
            .unwrap();
    let mut paths = 0;
    doc.walk(|n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
    assert_eq!(paths, 1);
    assert_eq!(limits.into_inner().unwrap(), [2, 1]);
}

#[test]
fn styles_may_have_more_parts_in_more_chunks() {
    let most = budget::MAX_STYLE_PARTS;
    let refused = |chunks: u64, parts: usize| {
        let text = svg(&format!("<rect style='{}'/>", ";".repeat(parts)));
        let read = || imported(&text, MAX_NODES).err();
        match with_at_least(chunks, || with_free(Some(u64::MAX), None, read)) {
            Some(SvgError::TooManyStyles(limit)) => Some(limit),
            other => {
                assert!(other.is_none(), "{other:?}");
                None
            }
        }
    };
    assert_eq!([refused(1, most + 1), refused(2, most + 1)], [Some(most), None]);
    assert_eq!(refused(2, 2 * most + 1), Some(2 * most));
}

/// What was left out before a linked file added its chunks is read again with them.
#[test]
fn an_import_short_of_room_runs_again_once_linked_files_make_some() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let linked = svg(r#"<g id="art"><rect width="1" height="1"/></g>"#);
    for body in [r##"<use href="a.svg#art"/>"##, r#"<image href="a.svg" width="1" height="1"/>"#] {
        let main = svg(body);
        let reads = |chunk: usize| {
            let count = AtomicUsize::new(0);
            let read = |path: &str| {
                if count.fetch_add(1, Ordering::Relaxed) == 0 {
                    crate::chunks::note_short(1, 1);
                }
                Some((linked.clone().into_bytes(), vectorcraft_doc::LinkInfo::new(path)))
            };
            let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
            let import = || crate::import::import(&main, &opts, MAX_NODES).map(|_| ());
            let imported = with_free(Some(u64::MAX), None, || with_chunks_of(chunk as u64, u64::MAX, import));
            assert!(imported.is_ok(), "{imported:?}");
            count.into_inner()
        };
        assert_eq!([reads(main.len().max(linked.len())), reads(usize::MAX)], [2, 1], "{body}");
    }
}

/// The first result stands when a linked file, shown by an image or a `<use>`, can't be read for the second.
#[test]
fn a_linked_file_gone_before_the_second_run_stays_in_the_result() {
    use std::sync::Mutex;

    let linked = svg(r#"<g id="art"><rect width="1" height="1"/></g>"#);
    let main = svg(r##"<use href="a.svg#art"/><use href="b.svg#art"/><image href="c.svg" width="1" height="1"/>"##);
    let imported = |gone: &str| {
        let reads = Mutex::new(vec![]);
        let read = |path: &str| {
            let name = std::path::Path::new(path).file_name()?.to_string_lossy().into_owned();
            let mut reads = reads.lock().unwrap();
            if reads.is_empty() {
                crate::chunks::note_short(1, 1);
            }
            let is_gone = name == gone && reads.contains(&name);
            reads.push(name);
            (!is_gone).then(|| (linked.clone().into_bytes(), vectorcraft_doc::LinkInfo::new(path)))
        };
        let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
        let import = || crate::import::import(&main, &opts, MAX_NODES);
        let (doc, warnings) = with_free(Some(u64::MAX), None, || with_chunks_of(main.len() as u64, u64::MAX, import)).unwrap();
        let mut shapes = 0;
        doc.walk(|n| shapes += usize::from(matches!(n.kind, NodeKind::Path { .. })));
        (reads.into_inner().unwrap().len(), shapes, warnings)
    };
    for gone in ["", "b.svg", "c.svg"] {
        assert_eq!(imported(gone), (6, 3, vec![]), "{gone}");
    }
}

/// The first result stands when linked art that it shows doesn't fit in the second, or an image nests too deep in it or
/// isn't well-formed, as the file is another by then.
#[test]
fn linked_art_that_does_not_fit_the_second_time_stays_in_the_result() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let rect = r#"<rect width="1" height="1"/>"#;
    let art = |body: &str| svg(&format!(r#"<g id="art">{body}</g>"#));
    let deep = format!("{}{rect}{}", "<g>".repeat(MAX_ELEMENT_DEPTH), "</g>".repeat(MAX_ELEMENT_DEPTH));
    let image = r#"<image href="b.svg" width="1" height="1"/>"#;
    for (second, by_then) in [(r##"<use href="b.svg#art"/>"##, rect.repeat(500)), (image, deep), (image, "<rect".to_string())] {
        let main = svg(&format!(r##"<use href="a.svg#art"/>{second}"##));
        let reads = AtomicUsize::new(0);
        let read = |path: &str| {
            let count = reads.fetch_add(1, Ordering::Relaxed);
            if count == 0 {
                crate::chunks::note_short(1, 1);
            }
            let is_changed = count >= 2 && path.ends_with("b.svg");
            Some((art(if is_changed { &by_then } else { rect }).into_bytes(), vectorcraft_doc::LinkInfo::new(path)))
        };
        let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
        let import = || crate::import::import(&main, &opts, 5);
        let (doc, warnings) = with_free(Some(u64::MAX), None, || with_chunks_of(main.len() as u64, u64::MAX, import)).unwrap();
        let mut shapes = 0;
        doc.walk(|n| shapes += usize::from(matches!(n.kind, NodeKind::Path { .. })));
        assert_eq!((shapes, warnings), (2, vec![]), "{second}");
        assert_eq!(reads.into_inner(), 4, "{second}");
    }
}

/// The first result stands when the second has lost an image to the limit on nested SVG images, which the file before
/// it reaches by then. The images in that file don't stand for the one that is lost.
#[test]
fn an_image_past_the_nested_image_limit_the_second_time_stays_in_the_result() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let rect = r#"<rect width="1" height="1"/>"#;
    let nested = format!(r#"<image href="data:image/svg+xml;base64,{}" width="1" height="1"/>"#, crate::base64_encode(svg(rect).as_bytes()));
    // Each group shows the one before it twice: 1,024 images, more than the three chunks here allow. The files count by
    // their lengths in the first run.
    let groups: String = (1..=10).map(|i| format!(r##"<g id="g{i}"><use href="#g{0}"/><use href="#g{0}"/></g>"##, i - 1)).collect();
    let many = format!(r##"<defs><g id="g0">{nested}</g>{groups}</defs><use href="#g10"/>"##);
    let main = svg(r#"<image href="a.svg" width="1" height="1"/><image href="b.svg" width="1" height="1"/>"#);
    let reads = AtomicUsize::new(0);
    let read = |path: &str| {
        let count = reads.fetch_add(1, Ordering::Relaxed);
        if count == 0 {
            crate::chunks::note_short(1, 1);
        }
        let is_changed = count >= 2 && path.ends_with("a.svg");
        Some((svg(if is_changed { &many } else { rect }).into_bytes(), vectorcraft_doc::LinkInfo::new(path)))
    };
    let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
    let import = || crate::import::import(&main, &opts, MAX_NODES);
    let (doc, warnings) = with_free(Some(u64::MAX), None, || with_chunks_of(main.len() as u64, u64::MAX, import)).unwrap();
    let mut shapes = 0;
    doc.walk(|n| shapes += usize::from(matches!(n.kind, NodeKind::Path { .. })));
    assert_eq!((shapes, warnings), (2, vec![]));
    assert_eq!(reads.into_inner(), 4);
}

/// Hidden art left out as the values it inherits are past one chunk's limit comes in once a linked file makes room.
#[test]
fn hidden_art_that_inherits_much_comes_in_with_the_room_of_linked_files() {
    let long = format!("0.5{}", "0".repeat(1997));
    let hidden = r#"<svg display="none" opacity="inherit"><rect width="9" height="9"/></svg>"#.repeat(600);
    let main = svg(&format!(r#"<g opacity="{long}">{hidden}</g><image href="a.svg" width="1" height="1"/>"#));
    let linked = svg(&format!(r#"<rect width="1" height="1"/><!--{}-->"#, " ".repeat(main.len())));
    let warnings = |chunk: usize| {
        let read = |path: &str| Some((linked.clone().into_bytes(), vectorcraft_doc::LinkInfo::new(path)));
        let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
        let import = || crate::import::import(&main, &opts, MAX_NODES);
        with_free(Some(u64::MAX), None, || with_chunks_of(chunk as u64, u64::MAX, import)).unwrap().1
    };
    assert_eq!(warnings(usize::MAX), ["hidden art was left out: the styles it inherits are too long"]);
    assert!(warnings(main.len()).is_empty());
}

/// An image that links to the imported SVG adds nothing when only the folder of that SVG is known. Another file
/// with the same text does.
#[test]
fn an_image_link_to_the_imported_svg_without_a_known_path_adds_no_chunks() {
    use std::sync::atomic::{AtomicU64, Ordering};

    let image = |href: &str| format!(r#"<image href="{href}" width="1" height="1"/>"#);
    let art = svg(r#"<g id="art"><rect width="1" height="1"/></g>"#);
    let shows_art = format!(r##"<use href="art.svg#art"/>{}"##, image("own.svg"));
    let cases = [(image("own.svg"), 0, 1), (shows_art, art.len(), 1), (image("own.svg") + &image("copy.svg"), 0, 2)];
    for (body, more, expected) in cases {
        let main = svg(&(body + &image("last.png")));
        let most = AtomicU64::new(0);
        let read = |path: &str| {
            if path.ends_with("last.png") {
                most.fetch_max(crate::chunks::most(1), Ordering::Relaxed);
                return None;
            }
            let text = if path.ends_with("art.svg") { &art } else { &main };
            Some((text.clone().into_bytes(), vectorcraft_doc::LinkInfo::new(path)))
        };
        let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
        let import = || crate::import::import(&main, &opts, MAX_NODES).map(|_| ());
        let imported = with_free(Some(u64::MAX), None, || with_chunks_of((main.len() + more) as u64, u64::MAX, import));
        assert!(imported.is_ok(), "{imported:?}");
        assert_eq!(most.into_inner(), expected, "{main}");
    }
}

/// The rules past what the style sheet of one chunk keeps apply, in an SVG and in an SVG image it shows.
#[test]
fn a_longer_drawing_keeps_more_style_rules() {
    let sheet = svg(&format!("<style>{}rect{{fill:#00f}}</style><rect width='1' height='1'/>", budget::rule_cut_short()));
    let image = svg(&format!(r#"<image href="data:image/svg+xml;base64,{}" width="10" height="10"/>"#, crate::base64_encode(sheet.as_bytes())));
    let blue = Paint::solid(Color::rgb8(0, 0, 255));
    for text in [sheet, image] {
        let read = || crate::import::import(&text, &ImportOptions::default(), MAX_NODES);
        let (doc, warnings) = with_at_least(2, || with_free(Some(u64::MAX), None, read)).unwrap();
        let mut fills = vec![];
        doc.walk(|n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                fills.push(n.appearance.fill_paint());
            }
        });
        assert!(fills.contains(&blue), "{fills:?} {warnings:?}");
    }
}

#[test]
fn inherited_values_past_one_chunk_need_free_memory() {
    let room = |chunks: u64, free: u64| with_at_least(chunks, || reading("<svg/>", || with_free(Some(free), None, super::prepass::inherited_room)));
    let one = room(1, 0);
    assert_eq!(one, 1 << 20);
    let some_more = SPARE_MEMORY + WRITTEN_COPIES * (one as u64 + 5);
    assert_eq!([room(2, 0), room(2, some_more), room(2, u64::MAX)], [one, one + 5, 2 * one]);
}

#[test]
fn filters_are_read_with_the_limits_of_each_chunk() {
    let big = "x".repeat(1 << 20);
    let refs = "&a;".repeat(20);
    let svg = format!(r#"<!DOCTYPE svg [<!ENTITY a "{big}">]><svg xmlns="{SVG_NS}" id="{refs}"><filter id="f"><feFlood/></filter></svg>"#);
    let filters = |chunks: u64, free: u64| {
        let read = || svg_filters(&svg, 10, |_| false).map(|(found, _)| found.len());
        with_at_least(chunks, || with_free(Some(free), None, read))
    };
    assert!(matches!(filters(1, u64::MAX), Err(SvgError::Parse(_))));
    assert!(matches!(filters(2, u64::MAX), Ok(1)));
    assert!(matches!(filters(2, 0), Err(SvgError::NoMemory)));
}
