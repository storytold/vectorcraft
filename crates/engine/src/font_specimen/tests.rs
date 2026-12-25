use super::*;
use craft_geom::shapes;

/// A block glyph `width` units wide.
fn block(width: f64) -> BezPath {
    Rect::new(20., 0., 20. + width, 600.).to_path(0.1)
}

/// The clipping groups for the specimen's pages, in order.
fn page_groups(doc: &Document) -> impl Iterator<Item = &Node> {
    doc.layers.iter().flat_map(|layer| layer.children().into_iter().flatten()).map(Arc::as_ref)
}

/// The art of the specimen's pages, in order, without their clipping rectangles.
fn art(doc: &Document) -> Vec<Arc<Node>> {
    page_groups(doc).flat_map(|page| page.children().into_iter().flatten().skip(1).cloned()).collect()
}

/// The text of a type node.
fn text_of(node: &Node) -> Option<String> {
    match &node.kind {
        NodeKind::Text(t) => Some(t.runs.iter().map(|run| run.text.as_str()).collect()),
        _ => None,
    }
}

/// The bounds of the glyph group that directly follows the label `label`.
fn glyphs_after(doc: &Document, label: &str) -> Option<Rect> {
    let art = art(doc);
    let at = art.iter().position(|node| text_of(node).as_deref() == Some(label))?;
    art.get(at + 1).filter(|node| matches!(node.kind, NodeKind::Group { .. })).and_then(|node| node.geometric_bounds())
}

/// The artboard whose page holds `bounds`, inset by the margin.
fn page_content(doc: &Document, bounds: Rect) -> Option<Rect> {
    let board = doc.artboards.iter().find(|board| board.rect.contains(bounds.center()))?;
    Some(board.rect.inset(-MARGIN))
}

fn wrap_text(text: &str, mut fits: impl FnMut(&str) -> Result<bool, String>) -> Result<Vec<&str>, String> {
    Ok(wrap(text, |line| fits(&text[line.range.clone()]))?.into_iter().map(|line| &text[line.range]).collect())
}

#[test]
fn oversized_size_lists_are_rejected_before_reading_entries() {
    let mut session = crate::Session::new();
    session.add_document(Document::new(600., 1000.), None);
    let mut sizes = vec![json!(12); MAX_SIZES];
    sizes.push(json!("invalid"));
    let result = session.execute(COMMAND, &json!({"sizes":sizes}));
    assert!(matches!(result, Err(crate::EngineError::BadParams { msg, .. }) if msg == "Use 1 to 12 distinct point sizes from 4 to 288."));
}

#[test]
fn sample_lines_borrow_text_and_enforce_both_limits() -> Result<(), String> {
    let letters = Letters::from([('A', (block(300.), 500))]);
    let line = "é".repeat(80);
    let sample = format!("{line}\r\r\n{}", "\n".repeat(18));
    let lines = sample_lines(&sample, &letters)?;
    assert_eq!(lines.len(), 20);
    assert_eq!(&*lines[0], line.as_str());
    assert_eq!(lines[0].as_ptr(), sample.as_ptr(), "the first line borrows the input text");
    assert!(lines[1..].iter().all(|line| line.is_empty()));
    let lines = sample_lines("first\u{2028}second\u{2029}\r\nlast", &letters)?;
    assert_eq!(lines, ["first", "second", "", "last"]);

    let error = "Use 1 to 20 proof lines of up to 80 characters each.";
    for invalid in [format!("{sample}\n"), format!("{sample}\u{2029}"), format!("{line}é"), format!("{line}\ré")] {
        assert_eq!(sample_lines(&invalid, &letters).err().as_deref(), Some(error));
    }
    assert_eq!(&*sample_lines("", &letters)?[0], "A");
    Ok(())
}

#[test]
fn the_specimen_compares_each_variation_axis_and_named_instance() -> Result<(), String> {
    let mut letters = Letters::from([('A', (block(300.), 500)), ('B', (block(700.), 900))]);
    let mut features = Features { weight_masters: "A=B".into(), ..Default::default() };
    features.weight_instances.insert(650, "Medium".into());
    features.apply(&mut letters)?;
    let (doc, ..) = specimen_document(&letters, "Proof", "", "AAA", &features, Some(&[24.]))?;
    let labels: Vec<String> = art(&doc).iter().filter_map(|node| text_of(node)).collect();
    for label in ["Proof", "Sizes", "24 pt", "Variation axes", "Weight 400", "Weight 650 · Medium", "Weight 900", "Glyphs", "U+0041"] {
        assert!(labels.iter().any(|text| text == label), "the specimen labels {label}: {labels:?}");
    }
    let light = glyphs_after(&doc, "Weight 400").ok_or("no glyphs at weight 400")?;
    let medium = glyphs_after(&doc, "Weight 650 · Medium").ok_or("no glyphs at weight 650")?;
    let heavy = glyphs_after(&doc, "Weight 900").ok_or("no glyphs at weight 900")?;
    assert!(light.width() < medium.width() && medium.width() < heavy.width(), "the outlines follow the axis: {light:?} {medium:?} {heavy:?}");
    Ok(())
}

#[test]
fn axis_comparisons_show_the_first_sample_line_that_is_not_blank() -> Result<(), String> {
    let mut letters = Letters::from([('A', (block(300.), 500)), ('B', (block(700.), 900))]);
    let features = Features { weight_masters: "A=B".into(), ..Default::default() };
    features.apply(&mut letters)?;
    // The size ladder above moves the comparison down, so compare the drawn line's size.
    let comparison = |sample| -> Result<Option<(f64, f64)>, String> {
        let (doc, ..) = specimen_document(&letters, "Proof", "", sample, &features, Some(&[24.]))?;
        Ok(glyphs_after(&doc, "Weight 400").map(|line| (line.width(), line.height())))
    };
    let shown = comparison("AAA")?;
    assert!(shown.is_some(), "the comparison draws the line");
    assert_eq!(comparison("\nAAA")?, shown, "a leading blank line is skipped");
    Ok(())
}

#[test]
fn italic_instance_caption_matches_the_exported_name() -> Result<(), String> {
    let mut letters = Letters::from([('A', (block(300.), 500)), ('B', (block(700.), 900))]);
    let mut features = Features { style: crate::font_export::Style::Italic, weight_masters: "A=B".into(), ..Default::default() };
    features.weight_instances.insert(650, "Medium".into());
    features.apply(&mut letters)?;
    let bytes = export(&letters, "Proof", "", "ttf")?;
    let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
    assert!(face.names().into_iter().any(|name| name.to_string().as_deref() == Some("Medium Italic")));
    assert_eq!(axis_caption(ttf_parser::Tag::from_bytes(b"wght"), 650., &letters), "Weight 650 · Medium Italic");
    Ok(())
}

#[test]
fn long_samples_wrap_inside_the_page_margins() -> Result<(), String> {
    use crate::font_export::SHAPE_DATA_BUILDS;

    let letters = Letters::from([('A', (block(300.), 500)), ('B', (block(400.), 600))]);
    let sample = "AB BA ABBA BABA AABB BBAA ABAB BABA AB BA ABBA ABABABABABABABABABAB";
    let builds = SHAPE_DATA_BUILDS.get();
    let (doc, ..) = specimen_document(&letters, "Proof", "", sample, &Features::default(), Some(&[72.]))?;
    assert_eq!(SHAPE_DATA_BUILDS.get() - builds, 1, "wrap probes and drawn lines share the font-wide shaping data");
    let groups: Vec<Rect> =
        art(&doc).iter().filter(|node| matches!(node.kind, NodeKind::Group { .. })).filter_map(|node| node.geometric_bounds()).collect();
    assert!(groups.len() > 3, "a 72 pt sample of {} characters takes several lines: {}", sample.len(), groups.len());
    for bounds in groups {
        let content = page_content(&doc, bounds).ok_or("glyphs off every page")?;
        assert!(bounds.x1 <= content.x1 + 1e-6, "glyphs at {bounds:?} reach past the right margin of {content:?}");
        assert!(bounds.y1 <= content.y1 + 1e-6, "glyphs at {bounds:?} reach past the bottom margin of {content:?}");
    }
    Ok(())
}

#[test]
fn width_and_height_measurements_share_glyph_bounds() -> Result<(), String> {
    let letters = Letters::from([('A', (block(300.), 500))]);
    let bytes = export(&letters, "Proof", "", "ttf")?;
    let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
    let glyph = face.glyph_index('A').ok_or("no glyph for A")?;
    let space = face.glyph_index(' ').ok_or("no glyph for space")?;
    assert!(glyph_bounds(&face, space).is_none());
    let lookups = RefCell::new(Vec::new());
    let bounds = cache_bounds(|glyph| {
        lookups.borrow_mut().push(glyph);
        glyph_bounds(&face, glyph)
    });
    let placed =
        [(glyph, 0., 0., Paint::solid(Color::BLACK)), (space, 500., 0., Paint::solid(Color::BLACK)), (glyph, 800., 0., Paint::solid(Color::BLACK))];
    assert!(reach(&placed[..2], &bounds).1 < reach(&placed, &bounds).1);
    assert_eq!(reach(&placed[..1], &bounds), reach(&placed[..2], &bounds), "a trailing space adds no width");
    let unspaced = [placed[0].clone(), (glyph, 500., 0., Paint::solid(Color::BLACK))];
    assert!(reach(&unspaced, &bounds).1 < reach(&placed, &bounds).1, "a space between glyphs adds width");
    let _ = line_metrics(&face, &placed, 24., &bounds);
    assert_eq!(*lookups.borrow(), [glyph, space], "each glyph's bounds are looked up once across the measurements");
    Ok(())
}

#[test]
fn wrapped_samples_keep_the_paragraph_direction() -> Result<(), String> {
    let letters = Letters::from([('א', (block(200.), 500)), ('A', (block(100.), 500)), ('ב', (block(400.), 500))]);
    let (doc, ..) = specimen_document(&letters, "Proof", "", "אאאא Aב", &Features::default(), Some(&[240.]))?;
    let nodes = art(&doc);
    let label = nodes.iter().position(|node| text_of(node).as_deref() == Some("240 pt")).ok_or("no sample label")?;
    let [first, second, ..] = &nodes[label + 1..] else { return Err("The sample does not wrap.".into()) };
    assert_eq!(first.children().map(|children| children.len()), Some(4));
    let [left, right] = second.children().ok_or("no continuation glyphs")?.as_slice() else {
        return Err("The continuation does not hold two glyphs.".into());
    };
    let left = left.geometric_bounds().ok_or("no left glyph bounds")?;
    let right = right.geometric_bounds().ok_or("no right glyph bounds")?;
    assert!(left.x1 < right.x0 && left.width() > right.width(), "the wider Hebrew glyph belongs to the left of the Latin glyph");
    Ok(())
}

#[test]
fn wrapped_samples_keep_bidi_embeddings_and_isolates() -> Result<(), String> {
    let letters = Letters::from([('A', (block(100.), 500)), ('ב', (block(400.), 500))]);
    for (open, close) in [('\u{202b}', '\u{202c}'), ('\u{2067}', '\u{2069}')] {
        let sample = format!("AAAA{open} Aב{close}");
        let (doc, ..) = specimen_document(&letters, "Proof", "", &sample, &Features::default(), Some(&[240.]))?;
        let nodes = art(&doc);
        let label = nodes.iter().position(|node| text_of(node).as_deref() == Some("240 pt")).ok_or("no sample label")?;
        let [first, second, ..] = &nodes[label + 1..] else { return Err("The sample does not wrap.".into()) };
        assert_eq!(first.children().map(|children| children.len()), Some(4));
        let [left, right] = second.children().ok_or("no continuation glyphs")?.as_slice() else {
            return Err("The continuation does not hold two glyphs.".into());
        };
        let left = left.geometric_bounds().ok_or("no left glyph bounds")?;
        let right = right.geometric_bounds().ok_or("no right glyph bounds")?;
        assert!(left.x1 < right.x0 && left.width() > right.width(), "U+{:04X} places the wider Hebrew glyph on the left", u32::from(open));
    }
    Ok(())
}

#[test]
fn a_large_glyph_set_continues_on_new_pages() -> Result<(), String> {
    let glyphs: Vec<(char, (BezPath, u16))> = ('A'..='Z').chain('a'..='z').chain('À'..='ÿ').map(|ch| (ch, (block(300.), 500))).collect();
    let letters = Letters {
        baseline: 800,
        glyphs: glyphs.into_iter().collect(),
        named_glyphs: Default::default(),
        plan: Default::default(),
        fitted_offsets: Default::default(),
        stand_ins: None,
    };
    let (doc, ..) = specimen_document(&letters, "Proof", "", "", &Features::default(), Some(&DEFAULT_SIZES))?;
    assert!(doc.artboards.len() > 2, "{} glyphs fill more than two pages: {}", letters.len(), doc.artboards.len());
    assert_eq!(page_groups(&doc).count(), doc.artboards.len());
    for (group, board) in page_groups(&doc).zip(&doc.artboards) {
        let NodeKind::Group { children, clip: true } = &group.kind else { return Err("The page art has no clipping group.".into()) };
        let (clip, page_art) = children.split_first().ok_or("The page art has no clipping rectangle.")?;
        assert_eq!(clip.geometric_bounds(), Some(board.rect));
        assert!(!page_art.is_empty());
        for node in page_art {
            let bounds = node.geometric_bounds().ok_or("art without bounds")?;
            let content = board.rect.inset(-MARGIN);
            assert!(content.inset(1e-6).contains_rect(bounds), "art at {bounds:?} crosses the margins of {content:?}");
        }
    }
    let codes = art(&doc).iter().filter_map(|node| text_of(node)).filter(|text| text.starts_with("U+")).count();
    assert_eq!(codes, letters.len(), "every mapped glyph has a cell");
    Ok(())
}

#[test]
fn wrapping_keeps_combining_marks_with_their_letter() -> Result<(), String> {
    let mut measured = vec![];
    let lines = wrap_text("abe\u{301}cd", |line| {
        measured.push(line.to_owned());
        Ok(line.chars().count() <= 3)
    })?;
    assert_eq!(lines, ["ab", "e\u{301}c", "d"]);
    assert!(!measured.iter().any(|line| line.ends_with('e')), "a line is measured without its combining mark: {measured:?}");
    let lines = wrap_text("ab cd ef", |line| Ok(line.chars().count() <= 5))?;
    assert_eq!(lines, ["ab cd", "ef"]);
    Ok(())
}

#[test]
fn wrapping_ignores_trailing_spaces_and_preserves_blank_lines() -> Result<(), String> {
    let fits = |line: &str| Ok(line.len() <= 4);
    assert_eq!(wrap_text("word ", fits)?, ["word"]);
    assert_eq!(wrap_text("word   ", fits)?, ["word"]);
    assert_eq!(wrap_text("", fits)?, [""]);
    assert_eq!(wrap_text("      ", fits)?, [""]);
    Ok(())
}

#[test]
fn wrapping_uses_consecutive_spaces_as_one_break() -> Result<(), String> {
    assert_eq!(wrap_text("A  B", |line| Ok(line.len() <= 1))?, ["A", "B"]);
    assert_eq!(wrap_text("A  B", |line| Ok(line.len() <= 4))?, ["A  B"]);
    assert_eq!(wrap_text("  A", |line| Ok(line.len() <= 1))?, ["A"]);
    Ok(())
}

#[test]
fn wrapping_uses_zero_width_spaces_as_breaks() -> Result<(), String> {
    let width = |line: &str| line.chars().filter(|&ch| ch != '\u{200b}').count();
    let narrow = |line: &str| Ok(width(line) <= 3);
    assert_eq!(wrap_text("ab\u{200b}cd", narrow)?, ["ab", "cd"]);
    assert_eq!(wrap_text("ab \u{200b} cd", narrow)?, ["ab", "cd"]);
    assert_eq!(wrap_text("ab \u{200b} cd", |line| Ok(width(line) <= 6))?, ["ab \u{200b} cd"]);
    assert_eq!(wrap_text(" \u{200b}ab\u{200b} ", narrow)?, ["ab"]);
    Ok(())
}

#[test]
fn wrapping_breaks_after_a_hyphen_before_splitting_the_next_component() -> Result<(), String> {
    let lines = wrap_text("well-made", |line| Ok(line.len() <= 6))?;
    assert_eq!(lines, ["well-", "made"]);
    Ok(())
}

#[test]
fn wrapping_tries_the_joined_span_before_breaking_at_a_soft_hyphen() -> Result<(), String> {
    for (text, limit) in [("A\u{ad}A", 2), ("X A\u{ad}A", 4), ("X A\u{ad}A\u{ad}A", 5)] {
        let lines = wrap(text, |line| {
            let width = text[line.range.clone()].chars().filter(|&ch| ch != SOFT_HYPHEN).count();
            let hyphen = if line.hyphenated { 4 } else { 0 };
            Ok(width + hyphen <= limit)
        })?;
        let shown: Vec<_> = lines.iter().map(|line| (&text[line.range.clone()], line.hyphenated)).collect();
        assert_eq!(shown, [(text, false)], "{text:?} fits on a single line without a visible hyphen");
    }
    Ok(())
}

#[test]
fn wrapping_uses_a_fitting_soft_break_when_the_joined_span_is_too_wide() -> Result<(), String> {
    let text = "X ab\u{ad}cdef";
    let lines = wrap(text, |line| {
        let width = text[line.range.clone()].chars().filter(|&ch| ch != SOFT_HYPHEN).count();
        let hyphen = if line.hyphenated { 2 } else { 0 };
        Ok(width + hyphen <= 4)
    })?;
    let shown: Vec<_> = lines.iter().map(|line| (&text[line.range.clone()], line.hyphenated)).collect();
    assert_eq!(shown, [("X", false), ("ab\u{ad}", true), ("cdef", false)]);
    Ok(())
}

#[test]
fn wrapping_reconsiders_soft_breaks_after_a_taken_soft_break() -> Result<(), String> {
    let text = "X ab\u{ad}cd\u{ad}efg";
    let lines = wrap(text, |line| {
        let width = text[line.range.clone()].chars().filter(|&ch| ch != SOFT_HYPHEN).count();
        let hyphen = if line.hyphenated { 1 } else { 0 };
        Ok(width + hyphen <= 4)
    })?;
    let shown: Vec<_> = lines.iter().map(|line| (&text[line.range.clone()], line.hyphenated)).collect();
    assert_eq!(shown, [("X", false), ("ab\u{ad}", true), ("cd\u{ad}", true), ("efg", false)]);
    Ok(())
}

#[test]
fn wrapping_reconsiders_soft_breaks_after_splitting_a_span() -> Result<(), String> {
    let text = "AAAA\u{ad}BBB";
    let lines = wrap(text, |line| {
        let width = text[line.range.clone()].chars().filter(|&ch| ch != SOFT_HYPHEN).count();
        let hyphen = if line.hyphenated { 1 } else { 0 };
        Ok(width + hyphen <= 3)
    })?;
    let shown: Vec<_> = lines.iter().map(|line| (&text[line.range.clone()], line.hyphenated)).collect();
    assert_eq!(shown, [("AAA", false), ("A\u{ad}", true), ("BBB", false)]);
    Ok(())
}

#[test]
fn samples_measure_and_draw_a_hyphen_only_at_a_taken_soft_break() -> Result<(), String> {
    for hyphen in ['\u{2010}', '-'] {
        let mut letters = Letters::from([('A', (block(300.), 500)), ('-', (block(100.), 200))]);
        if hyphen == '\u{2010}' {
            letters.glyphs.insert(hyphen, (block(150.), 200));
        }
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let hb = harfrust::FontRef::from_index(&bytes, 0).map_err(|e| e.to_string())?;
        let setter = Setter { hb: &hb, letters: &letters, data: ShapeData::new(&face, &hb, &letters) };
        let hyphen_bounds = face.glyph_index(hyphen).and_then(|glyph| glyph_bounds(&face, glyph)).ok_or("no hyphen outline")?;
        let expected_width = hyphen_bounds.width() * 240. / f64::from(face.units_per_em());
        let sample = "AAAA\u{ad}AA";
        let mut draw = |text, size| -> Result<Vec<Vec<Rect>>, String> {
            let mut pages = Pages::new("Proof");
            setter.set(&mut face, Some(&mut pages), &Features::default(), text, size, None).map_err(SpecimenError::from)?;
            pages
                .art
                .iter()
                .map(|line| {
                    line.children()
                        .ok_or_else(|| "no line glyphs".to_owned())?
                        .iter()
                        .map(|glyph| glyph.geometric_bounds().ok_or_else(|| "no glyph bounds".to_owned()))
                        .collect()
                })
                .collect()
        };

        let wrapped = draw(sample, 240.)?;
        assert_eq!(wrapped.iter().map(Vec::len).collect::<Vec<_>>(), [5, 2], "the first line ends with a drawn hyphen");
        let last = wrapped[0][4];
        assert!(last.x0 > wrapped[0][3].x1 && (last.width() - expected_width).abs() < 1e-6, "the last glyph is {hyphen}");

        let unhyphenated = draw(sample, 260.)?;
        assert_eq!(unhyphenated.iter().map(Vec::len).collect::<Vec<_>>(), [4, 2], "the hyphen outline would exceed the margin");
        assert_eq!(draw(sample, 144.)?, draw("AAAAAA", 144.)?, "an untaken soft hyphen adds no outline or spacing");
        assert_eq!(draw("AAAA\u{ad}", 144.)?, draw("AAAA", 144.)?, "a soft hyphen at the end adds no outline or spacing");
    }
    Ok(())
}

#[test]
fn wrapping_keeps_cjk_closing_punctuation_with_the_preceding_character() -> Result<(), String> {
    let lines = wrap_text("日本。語", |line| Ok(line.chars().count() <= 2))?;
    assert_eq!(lines, ["日", "本。", "語"]);
    Ok(())
}

#[test]
fn wrapping_keeps_a_combining_mark_with_its_space() -> Result<(), String> {
    let mut measured = Vec::new();
    let lines = wrap_text("ab \u{301}c", |line| {
        measured.push(line.to_owned());
        Ok(line.chars().count() <= 3)
    })?;
    assert_eq!(lines, ["ab", " \u{301}c"]);
    assert!(!measured.iter().any(|line| line.starts_with('\u{301}') || line.ends_with(' ')), "a space cluster is split in {measured:?}");
    Ok(())
}

#[test]
fn wrapping_keeps_devanagari_conjuncts_whole() -> Result<(), String> {
    let mut measured = Vec::new();
    let lines = wrap_text("abक्\u{0937}cd", |line| {
        measured.push(line.to_owned());
        Ok(line.chars().count() <= 3)
    })?;
    assert_eq!(lines, ["ab", "क्\u{0937}", "cd"]);
    assert!(!measured.iter().any(|line| line.ends_with('\u{094d}') || line.starts_with('\u{0937}')), "a conjunct is split in {measured:?}");
    Ok(())
}

#[test]
fn positioned_marks_fit_below_the_label_and_inside_the_page() -> Result<(), String> {
    let letters = Letters::from([('A', (block(300.), 500)), ('\u{301}', (block(100.), 0))]);
    let bytes = export(&letters, "Proof", "", "ttf")?;
    let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
    let base = face.glyph_index('A').ok_or("no base glyph")?;
    let mark = face.glyph_index('\u{301}').ok_or("no mark glyph")?;
    let placed =
        [(base, 0., 0., Paint::solid(Color::BLACK)), (mark, 0., 2000., Paint::solid(Color::BLACK)), (mark, 0., -2000., Paint::solid(Color::BLACK))];
    let caption = Caption { label: "72 pt", heading: Some("Sizes") };
    let mut pages = Pages::new("Proof");
    pages.label(MARGIN, MARGIN + TITLE_SIZE, "Proof", TITLE_SIZE, Pages::width())?;
    pages.y = PAGE.1 - MARGIN - 120.;
    let bounds = cache_bounds(|glyph| glyph_bounds(&face, glyph));
    pages.sample_line(&face, &placed, 72., 0., Some(&caption), &bounds)?;
    pages.sample_line(&face, &placed, 72., 0., None, &bounds)?;
    pages.finish_page()?;
    let doc = pages.doc;
    let second_page = doc.artboards.get(1).ok_or("the first line did not move to a new page")?;
    let content = second_page.rect.inset(-MARGIN);
    let page = page_groups(&doc).nth(1).ok_or("no art for the second page")?;
    let [_, heading, label, first, second] = page.children().ok_or("no art in the second page group")?.as_slice() else {
        return Err("The second page does not hold the heading, label, and both sample lines.".into());
    };
    assert_eq!(text_of(heading).as_deref(), Some("Sizes"));
    let label = label.geometric_bounds().ok_or("no label bounds")?;
    let first = first.geometric_bounds().ok_or("no first line bounds")?;
    let second = second.geometric_bounds().ok_or("no second line bounds")?;
    assert!(label.y1 <= first.y0, "the first line crosses its label: {first:?}, {label:?}");
    assert!(first.y1 <= second.y0 + 1e-6, "the lines overlap: {first:?}, {second:?}");
    assert!(content.inset(1e-6).contains_rect(first.union(second)), "the sample lines cross the page margins");

    let mut pages = Pages::new("Proof");
    let error = pages.sample_line(&face, &placed, 288., 0., None, &bounds).err().ok_or("a clipped sample was laid out")?;
    assert_eq!(error, "The sample does not fit on a page at 288 pt.");
    Ok(())
}

#[test]
fn labels_accept_characters_covered_by_different_faces() -> Result<(), String> {
    let fonts = FontDb::with_font_dirs(Vec::new());
    for (ch, family) in [('\u{f1234}', "Specimen Label One"), ('\u{f1236}', "Specimen Label Two")] {
        let letters = Letters::from([(ch, (block(100.), 500))]);
        assert_eq!(fonts.add_font(export(&letters, family, "", "ttf")?), 1);
    }
    let label = "\u{f1234}\u{f1236}";
    assert!(!fonts.loaded_faces().iter().any(|face| label.chars().all(|ch| face.covers(ch))));
    assert_eq!(check_label_coverage(&fonts, label), Ok(()));
    assert_eq!(check_label_coverage(&fonts, "\u{f1234}\u{10ffff}"), Err("The specimen needs a font to draw this label.\n\u{f1234}\u{10ffff}".into()));
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn labels_load_a_fallback_face_on_demand() -> Result<(), String> {
    let family = "Specimen Catalog Test";
    let ch = '\u{f1235}';
    let letters = Letters::from([('A', (block(100.), 500)), (ch, (block(200.), 500))]);
    let dir = vectorcraft_testkit::TempDir::new("specimen-label-fallback");
    std::fs::write(dir.join("specimen.ttf"), export(&letters, family, "", "ttf")?).map_err(|e| e.to_string())?;
    let fonts = FontDb::with_font_dirs(vec![dir.to_path_buf()]);
    assert!(!fonts.loaded_faces().iter().any(|face| face.covers(ch)));

    let label = format!("A {ch}");
    assert_eq!(check_label_coverage(&fonts, &label), Ok(()));
    assert!(fonts.loaded_faces().iter().any(|face| face.family == family && face.covers(ch)));
    Ok(())
}

#[test]
fn collected_outline_supplies_its_own_bounds() {
    let bounds = Rect::new(32_700., -100., 33_000., 500.);
    let path = bounds.to_path(0.1);
    assert_eq!(Outline(path.clone()).finish(), Some((path, bounds)));
    assert!(Outline(BezPath::new()).finish().is_none());
}

#[test]
fn glyph_bounds_stop_at_the_drawn_curve() -> Result<(), String> {
    let mut path = BezPath::new();
    path.move_to((0., 0.));
    path.quad_to((200., 2400.), (400., 0.));
    path.close_path();
    let letters = Letters::from([('A', (path, 500))]);
    let bytes = export(&letters, "Proof", "", "ttf")?;
    let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
    let glyph = face.glyph_index('A').ok_or("no glyph for A")?;
    let bounds = glyph_bounds(&face, glyph).ok_or("no bounds for A")?;
    assert_eq!(bounds.y1, 1200.);
    Ok(())
}

#[test]
fn outline_budget_counts_repeated_glyphs_across_sample_lines() -> Result<(), String> {
    let letters = Letters::from([('A', (block(300.), 500))]);
    let bytes = export(&letters, "Proof", "", "ttf")?;
    let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
    let glyph = face.glyph_index('A').ok_or("no glyph for A")?;
    let mut pen = Outline(BezPath::new());
    face.outline_glyph(glyph, &mut pen).ok_or("no outline for A")?;
    let mut pages = Pages::new("Proof");
    pages.remaining_outline_elements = 2 * pen.0.elements().len();

    let placed = [(glyph, 0., 0., Paint::solid(Color::BLACK)), (glyph, 500., 0., Paint::solid(Color::BLACK))];
    let bounds = cache_bounds(|glyph| glyph_bounds(&face, glyph));
    pages.sample_line(&face, &placed, 24., 0., None, &bounds)?;
    let overflow = pages.sample_line(&face, &placed[..1], 24., 0., None, &bounds);
    assert_eq!(overflow, Err("The specimen is too large to export. Use fewer sizes or a shorter sample.".into()));
    Ok(())
}

#[test]
fn a_glyph_wider_than_the_page_is_reported_unless_layout_is_cancelled() -> Result<(), String> {
    let letters = Letters::from([('A', (block(2200.), 2300))]);
    let layout = || specimen_document(&letters, "Proof", "", "A", &Features::default(), Some(&[288.]));
    let error = layout().err().ok_or("a clipped sample was laid out")?;
    assert_eq!(error.to_string(), "The sample does not fit across the page at 288 pt.\nA");

    let token = cancel::CancelToken::new();
    token.cancel();
    let error = cancel::scope(&token, None, layout).err();
    assert!(matches!(error, Some(SpecimenError::Cancelled(_))), "{error:?}");
    Ok(())
}

#[test]
fn a_single_glyph_fits_without_its_trailing_advance() -> Result<(), String> {
    let letters = Letters::from([('A', (block(300.), 16000))]);
    let layout = specimen_document(&letters, "Proof", "", "A", &Features::default(), Some(&[72.]));
    assert_eq!(layout.as_ref().map(|(_, sizes, _)| sizes.as_slice()).map_err(ToString::to_string), Ok(&[72.][..]));
    let (doc, ..) = layout?;
    let ink = glyphs_after(&doc, "72 pt").ok_or("no glyph at 72 pt")?;
    let content = page_content(&doc, ink).ok_or("the glyph is off every page")?;
    assert!(content.inset(1e-6).contains_rect(ink), "the glyph fits inside the page margins");
    Ok(())
}

#[test]
fn a_glyph_taller_than_the_page_is_reported_and_kept_on_the_page_when_it_fits() -> Result<(), String> {
    let tall = Rect::new(20., -200., 320., 2800.).to_path(0.1);
    let letters = Letters::from([('A', (tall, 400))]);
    let error = specimen_document(&letters, "Proof", "", "A", &Features::default(), Some(&[288.])).err().ok_or("a clipped sample was laid out")?;
    assert_eq!(error.to_string(), "The sample does not fit on a page at 288 pt.");
    let (doc, ..) = specimen_document(&letters, "Proof", "", "A", &Features::default(), Some(&[48.]))?;
    for node in art(&doc) {
        let bounds = node.geometric_bounds().ok_or("art without bounds")?;
        let content = page_content(&doc, bounds).ok_or("art off every page")?;
        assert!(content.inset(1e-6).contains_rect(bounds), "art at {bounds:?} reaches past the margins of {content:?}");
    }
    Ok(())
}

#[test]
fn a_tall_glyph_outside_the_sample_does_not_change_line_height() -> Result<(), String> {
    let tall = Rect::new(20., -200., 320., 2800.).to_path(0.1);
    let features = Features::default();
    let regular = Letters::from([('A', (block(300.), 400))]);
    let mixed = Letters::from([('A', (block(300.), 400)), ('B', (tall, 400))]);
    let (regular, ..) = specimen_document(&regular, "Proof", "", "A", &features, Some(&[288.]))?;
    let (mixed, ..) = specimen_document(&mixed, "Proof", "", "A", &features, Some(&[288.]))?;
    let regular = glyphs_after(&regular, "288 pt").ok_or("no sample glyphs in the regular font")?;
    let mixed = glyphs_after(&mixed, "288 pt").ok_or("no sample glyphs in the mixed font")?;
    assert_eq!(regular, mixed);
    Ok(())
}

#[test]
fn a_near_page_height_sample_shares_a_fresh_page_with_its_heading() -> Result<(), String> {
    let tall = Rect::new(20., -200., 320., 2800.).to_path(0.1);
    let letters = Letters::from([('A', (tall, 400))]);
    let (doc, ..) = specimen_document(&letters, "Proof", "", "A", &Features::default(), Some(&[228.]))?;
    let page = page_groups(&doc).nth(1).ok_or("the sample did not move to a fresh page")?;
    let [clip, heading, label, glyphs] = page.children().ok_or("no art on the second page")?.as_slice() else {
        return Err("The second page does not hold the heading, label, and sample together.".into());
    };
    assert_eq!(text_of(heading).as_deref(), Some("Sizes"));
    assert_eq!(text_of(label).as_deref(), Some("228 pt"));
    let bounds = glyphs.geometric_bounds().ok_or("no sample glyph bounds")?;
    let page = clip.geometric_bounds().ok_or("no page bounds")?;
    assert!(page.contains_rect(bounds), "the sample at {bounds:?} crosses the page boundary {page:?}");
    assert!(page.inset(-MARGIN).inset(1e-6).contains_rect(bounds), "the sample at {bounds:?} crosses the page margins");
    Ok(())
}

#[test]
fn a_near_page_height_sample_moves_past_a_heading_that_cannot_fit_with_it() -> Result<(), String> {
    let tall = Rect::new(20., -200., 320., 2800.).to_path(0.1);
    let letters = Letters::from([('A', (tall, 400))]);
    let (doc, ..) = specimen_document(&letters, "Proof", "", "A", &Features::default(), Some(&[234.]))?;
    let sample = glyphs_after(&doc, "234 pt").ok_or("no sample below the caption")?;
    let content = page_content(&doc, sample).ok_or("the sample is off every page")?;
    assert!(content.inset(1e-6).contains_rect(sample), "the sample at {sample:?} crosses the page margins of {content:?}");
    let first_page = page_groups(&doc).next().ok_or("no first page")?;
    assert!(first_page.children().into_iter().flatten().any(|node| text_of(node).as_deref() == Some("Sizes")));
    Ok(())
}

#[test]
fn wide_and_tall_glyphs_fit_their_grid_cells() -> Result<(), String> {
    let tall = Rect::new(20., -1500., 320., 2500.).to_path(0.1);
    // D reaches only below the baseline and E only above it, so each needs its own side's limit.
    let deep = Rect::new(20., -1500., 320., -100.).to_path(0.1);
    let high = Rect::new(20., 0., 320., 2500.).to_path(0.1);
    let letters = Letters::from([('A', (block(2400.), 2500)), ('B', (block(300.), 400)), ('C', (tall, 400)), ('D', (deep, 400)), ('E', (high, 400))]);
    let features = Features::default();
    let (specimen, ..) = specimen_document(&letters, "Proof", "", "A", &features, Some(&[12.]))?;
    let mut bytes = export(&letters, "Proof", "", "ttf")?;
    let head = ttf_parser::RawFace::parse(&bytes, 0)
        .map_err(|error| error.to_string())?
        .table_records
        .into_iter()
        .find(|table| table.tag == ttf_parser::Tag::from_bytes(b"head"))
        .ok_or("no head table")?
        .offset as usize;
    // Give the face global bounds that are taller than the nominal row but shorter than C's ink.
    bytes[head + 38..head + 40].copy_from_slice(&(-500i16).to_be_bytes());
    bytes[head + 42..head + 44].copy_from_slice(&1200i16.to_be_bytes());
    let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
    let mut pages = Pages::new("Proof");
    glyph_grid(&mut pages, &face, &letters, &features)?;
    pages.finish_page()?;
    for doc in [&specimen, &pages.doc] {
        let art = art(doc);
        let mut cells = 0;
        for pair in art.windows(2) {
            let (NodeKind::Path { .. }, NodeKind::Group { .. }) = (&pair[0].kind, &pair[1].kind) else { continue };
            let (cell, glyph) = (pair[0].geometric_bounds().ok_or("no cell")?, pair[1].geometric_bounds().ok_or("no glyph")?);
            let label_top = cell.y1 - LABEL_SIZE * 2.4;
            assert!(glyph.y0 >= cell.y0 - 1e-6, "the glyph at {glyph:?} crosses the top of its cell {cell:?}");
            assert!(glyph.y1 <= label_top + 1e-6, "the glyph at {glyph:?} reaches into the code label below {label_top}");
            assert!(cell.inset(1e-6).contains_rect(glyph), "the glyph at {glyph:?} spills out of its cell {cell:?}");
            assert!((glyph.center().x - cell.center().x).abs() < 1e-6, "the glyph at {glyph:?} is centered in its cell {cell:?}");
            let content = page_content(doc, cell).ok_or("the cell is off every page")?;
            assert!(content.inset(1e-6).contains_rect(glyph), "the glyph at {glyph:?} crosses the page margins {content:?}");
            cells += 1;
        }
        assert_eq!(cells, 5, "each glyph has a cell");
    }
    Ok(())
}

#[test]
fn default_sizes_skip_a_wide_glyph_and_explicit_sizes_stay_strict() -> Result<(), String> {
    let expected = [48., 36., 24., 18., 12.];
    let letters = Letters::from([('A', (block(9000.), 10000))]);
    let direct = specimen(&letters, "Proof", "", "A", &Features::default(), None);
    assert_eq!(direct.map(|pdf| pdf.sizes).map_err(String::from), Ok(expected.to_vec()));

    let mut doc = Document::new(10000., 1000.);
    doc.artboards[0].name = "A".into();
    let layer = doc.layers[0].id;
    let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20., 200., 9020., 800.)), Appearance::default_art());
    doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
    let mut session = crate::Session::new();
    session.add_document(doc, None);
    let result = session.execute(COMMAND, &json!({"family":"Proof"}));
    assert_eq!(result.map(|value| value["sizes"].clone()).map_err(|e| e.to_string()), Ok(json!(expected)));

    let explicit = session.execute(COMMAND, &json!({"family":"Proof","sizes":[72]}));
    assert!(matches!(explicit, Err(crate::EngineError::BadParams { msg, .. }) if msg == "The sample does not fit across the page at 72 pt.\nA"));
    Ok(())
}

#[test]
fn default_sizes_skip_a_tall_axis_comparison() -> Result<(), String> {
    let tall = Rect::new(20., 0., 320., 11000.).to_path(0.1);
    let mut letters = Letters::from([('A', (block(300.), 500)), ('B', (tall, 500))]);
    let features = Features { weight_masters: "A=B".into(), ..Default::default() };
    features.apply(&mut letters)?;
    let (doc, sizes, _) = specimen_document(&letters, "Proof", "", "A", &features, None)?;
    assert_eq!(sizes, DEFAULT_SIZES);
    assert!(glyphs_after(&doc, "48 pt").is_some());
    assert!(glyphs_after(&doc, "Weight 900").is_some());
    assert!(glyphs_after(&doc, "72 pt").is_some());
    Ok(())
}

#[test]
fn a_smaller_explicit_size_rescues_a_tall_axis_comparison() -> Result<(), String> {
    let tall = Rect::new(20., -15500., 320., 15500.).to_path(0.1);
    let mut letters = Letters::from([('A', (block(300.), 500)), ('B', (tall, 500))]);
    let features = Features { weight_masters: "A=B".into(), ..Default::default() };
    features.apply(&mut letters)?;
    let at_24 = specimen_document(&letters, "Proof", "", "A", &features, Some(&[24.]));
    assert_eq!(at_24.err().map(String::from).as_deref(), Some("The sample does not fit on a page at 24 pt."));

    let at_12 = specimen_document(&letters, "Proof", "", "A", &features, Some(&[12.]));
    assert_eq!(at_12.as_ref().map(|(_, sizes, _)| sizes.as_slice()).map_err(ToString::to_string), Ok(&[12.][..]));
    let (doc, _, _) = at_12?;
    let heavy = glyphs_after(&doc, "Weight 900").ok_or("no glyphs at weight 900")?;
    let content = page_content(&doc, heavy).ok_or("the comparison is off every page")?;
    assert!(content.inset(1e-6).contains_rect(heavy), "the comparison crosses the page margins");

    let (doc, sizes, comparison_size) = specimen_document(&letters, "Proof", "", "A", &features, Some(&[36., 12., 24.]))?;
    assert_eq!(sizes, [36., 12., 24.]);
    assert_eq!(comparison_size, Some(12.));
    let fallback = glyphs_after(&doc, "Weight 900").ok_or("no comparison at the fallback size")?;
    assert!((fallback.height() - heavy.height()).abs() < 1e-6, "the comparison uses the fitting 12 pt size");

    let none_fit = specimen_document(&letters, "Proof", "", "A", &features, Some(&[48., 36., 24.]));
    assert_eq!(none_fit.err().map(String::from).as_deref(), Some("The sample does not fit on a page at 24 pt."));
    Ok(())
}

fn glyph_document() -> Result<Document, String> {
    let mut doc = Document::new(600., 1000.);
    doc.artboards[0].name = "A".into();
    let layer = doc.layers[0].id;
    let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(50., 200., 500., 800.)), Appearance::default_art());
    doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
    Ok(doc)
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn font_exports_only_record_successful_file_writes() -> Result<(), String> {
    let mut session = crate::Session::new();
    session.add_document(glyph_document()?, None);
    let dir = vectorcraft_testkit::TempDir::new("font-export-journal");
    for (id, name, mut params) in [
        ("document.exportFont", "proof.ttf", json!({"family":"Proof","format":"ttf"})),
        (COMMAND, "proof.pdf", json!({"family":"Proof","sizes":[12]})),
    ] {
        let start = session.journal.len();
        let inline = session.execute(id, &params).map_err(|e| e.to_string())?;
        assert!(inline["dataBase64"].is_string(), "{id} returns the bytes");
        assert!(session.journal_for_action(start).is_empty(), "{id} records no step for bytes");

        params["path"] = json!("");
        assert!(session.execute(id, &params).is_err(), "{id} refuses an empty path");
        assert!(session.journal_for_action(start).is_empty(), "{id} records no step for a refused request");

        params["path"] = json!(dir.join("missing-folder").join(name));
        assert!(session.execute(id, &params).is_err(), "{id} cannot write to a missing folder");
        assert!(session.journal_for_action(start).is_empty(), "{id} records no step for a failed write");

        let path = dir.join(name);
        params["path"] = json!(path);
        session.execute(id, &params).map_err(|e| e.to_string())?;
        assert!(path.is_file(), "{id} writes the requested file");
        assert_eq!(session.journal_for_action(start), [(id.to_owned(), params)], "{id} records the successful write with its path");
    }
    Ok(())
}

#[test]
fn pathless_font_exports_read_the_dialog_preview() -> Result<(), String> {
    let mut doc = glyph_document()?;
    doc.artboards[0].name = "Unmapped".into();
    let mut session = crate::Session::new();
    session.add_document(doc, None);
    session.begin_interaction("Rename Artboard").map_err(|e| e.to_string())?;
    session.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    session.preview("artboard.rename", &json!({"index":0,"name":"A"})).map_err(|e| e.to_string())?;
    for (id, params) in [("document.exportFont", json!({"family":"Proof","format":"ttf"})), (COMMAND, json!({"family":"Proof","sizes":[12]}))] {
        let glyphs = session.execute(id, &params).map(|result| result["glyphs"].as_u64()).map_err(|e| e.to_string());
        assert_eq!(glyphs, Ok(Some(1)), "{id} exports the mapped glyph in the preview");
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn font_file_exports_survive_canceling_a_dialog_preview() -> Result<(), String> {
    let mut doc = glyph_document()?;
    let rect = doc.default_new_artboard_rect();
    doc.artboards.push(vectorcraft_doc::Artboard { id: 2, name: "B".into(), rect, ..doc.artboards[0].clone() });
    let layer = doc.layers[0].id;
    let glyph = shapes::rectangle(Rect::new(rect.x0 + 50., 200., rect.x0 + 500., 800.));
    let node = Node::path(doc.alloc_id(), glyph, Appearance::default_art());
    doc.insert(Some(layer), 1, node).map_err(|e| e.to_string())?;

    let mut session = crate::Session::new();
    session.add_document(doc, None);
    let dir = vectorcraft_testkit::TempDir::new("font-export-preview");
    for (id, name, params) in [
        ("document.exportFont", "proof.ttf", json!({"family":"Proof","format":"ttf"})),
        (COMMAND, "proof.pdf", json!({"family":"Proof","sizes":[12]})),
    ] {
        let start = session.journal.len();
        session.begin_interaction("Rename Artboard").map_err(|e| e.to_string())?;
        session.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
        session.preview("artboard.rename", &json!({"index":1,"name":"Unmapped"})).map_err(|e| e.to_string())?;

        let path = dir.join(name);
        let mut file_params = params.clone();
        file_params["path"] = json!(path);
        let written = session.execute(id, &file_params).map_err(|e| e.to_string())?;
        let inline = session.execute(id, &params).map_err(|e| e.to_string())?;
        assert!(inline["dataBase64"].is_string(), "{id} returns the preview bytes");
        assert_eq!(inline["glyphs"].as_u64(), Some(1), "{id} reads the preview without a path");

        session.cancel_interaction().map_err(|e| e.to_string())?;
        assert!(path.is_file(), "{id} writes the requested file");
        assert_eq!(session.journal_for_action(start), [(id.to_owned(), file_params)], "{id} keeps the file step after canceling the preview");
        assert_eq!(written["glyphs"].as_u64(), Some(2), "{id} writes the base drawing");
    }
    Ok(())
}

#[test]
fn export_font_specimen_writes_a_pdf_from_the_artboards() -> Result<(), String> {
    let mut session = crate::Session::new();
    session.add_document(glyph_document()?, None);
    let params = json!({"family":"Proof","sizes":[36, 12]});
    let result = session.execute(COMMAND, &params).map_err(|e| e.to_string())?;
    assert_eq!((result["format"].as_str(), result["pages"].as_u64(), result["glyphs"].as_u64()), (Some("pdf"), Some(1), Some(1)));
    assert_eq!(result["sizes"], json!([36., 12.]));
    assert_eq!(result.get("comparisonSize"), Some(&Value::Null));
    let data = result["dataBase64"].as_str().ok_or("no PDF data")?;
    let bytes = vectorcraft_format::base64_decode(data).ok_or("the PDF data is not base64")?;
    assert!(bytes.starts_with(b"%PDF-"), "the specimen is a PDF");
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("/FontFile") && !text.contains("/ToUnicode"), "the title, captions and labels are outlines, not text in an embedded font");
    let token = cancel::CancelToken::new();
    token.cancel();
    let result = cancel::scope(&token, None, || session.execute(COMMAND, &params));
    assert!(matches!(result, Err(crate::EngineError::Cancelled)), "{result:?}");
    for bad_sizes in [json!([]), json!([12, 12]), json!([3]), json!([300]), json!(["12"])] {
        let error = session.execute(COMMAND, &json!({"family":"Proof","sizes":bad_sizes})).err().ok_or("bad sizes were accepted")?.to_string();
        assert!(error.contains("point sizes"), "{bad_sizes}: {error}");
    }
    assert!(session.execute(COMMAND, &json!({"family":"Proof","format":"pdf"})).is_err(), "an unknown option is refused");
    assert!(session.execute(COMMAND, &json!({})).is_err(), "a family is required when none is saved");
    Ok(())
}

#[test]
fn export_font_specimen_reports_the_axis_comparison_size() -> Result<(), String> {
    let mut doc = Document::new(600., 1000.);
    doc.artboards[0].name = "A".into();
    doc.artboards.push(vectorcraft_doc::Artboard { id: 2, name: "B".into(), rect: doc.default_new_artboard_rect(), ..doc.artboards[0].clone() });
    let layer = doc.layers[0].id;
    for (index, width) in [300., 400.].into_iter().enumerate() {
        let x = doc.artboards[index].rect.x0;
        let glyph = shapes::rectangle(Rect::new(x + 50., 200., x + 50. + width, 800.));
        let node = Node::path(doc.alloc_id(), glyph, Appearance::default_art());
        doc.insert(Some(layer), index, node).map_err(|e| e.to_string())?;
    }
    let mut session = crate::Session::new();
    session.add_document(doc, None);
    for (sizes, comparison_size) in [(&[36., 12., 24.][..], 24.), (&[48., 36.][..], 36.)] {
        let params = json!({"family":"Proof","sample":"A","features":{"weightMasters":"A=B"},"sizes":sizes});
        let result = session.execute(COMMAND, &params).map_err(|e| e.to_string())?;
        assert_eq!(result["sizes"], json!(sizes));
        assert_eq!(result["comparisonSize"], json!(comparison_size));
    }
    Ok(())
}

/// The specimen refuses to replace the drawing's own file and the file a saved drawing was read from.
#[test]
fn export_font_specimen_refuses_both_files_of_an_open_drawing() -> Result<(), String> {
    let mut session = crate::Session::new();
    session.add_document(Document::new(600., 1000.), None);
    let folder = std::env::temp_dir().join("vectorcraft-font-specimen-save-as");
    let saved = folder.join("saved.pdf").to_string_lossy().into_owned();
    let source = folder.join("source.pdf").to_string_lossy().into_owned();
    let state = session.active_mut().ok_or("missing drawing")?;
    state.path = Some(saved.clone());
    state.links_from = Some(source.clone());
    for path in [saved, source] {
        let error = session.execute(COMMAND, &json!({"family":"Proof","path":path})).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.contains("Choose a specimen destination other than an open drawing."), "{path}: {error}");
    }
    Ok(())
}
