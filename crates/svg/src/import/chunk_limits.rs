//! Tests that the import's limits hold for each chunk of an SVG ([`crate::chunks`]).

use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

use super::budget::{self, Cost, MAX_COPIED_STYLES, MAX_RULE_TESTS, MAX_SELECTOR_TESTS, MAX_WALKED, STYLE_COPIES};
use super::*;
use crate::chunks::{WRITTEN_COPIES, reading, with_at_least};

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
