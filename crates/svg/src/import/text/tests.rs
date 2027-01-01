use super::*;
use vectorcraft_doc::Document;

#[test]
fn html_label_quota_does_not_expose_hidden_text() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject id="a" width="160" height="40">
        <div xmlns="http://www.w3.org/1999/xhtml">A<span style="visibility:visible">B</span></div>
        </foreignObject><use href="#a" visibility="hidden"/></svg>"##;
    let xml = roxmltree::Document::parse(svg).unwrap();
    let t = xml.root_element().first_element_child().unwrap();
    let u = t.next_sibling_element().unwrap();
    let cx = Ctx::new(&xml, 96.0);
    let mut slots = TextSlots { texts: vec![cx.label(t).unwrap().0], ..Default::default() };
    assert_eq!(slots.texts[0].obj.plain_text(), "AB");
    let mut inst = Instances { work: Instances::most(), ..Default::default() };
    let mut warnings = vec![];
    assert_eq!(use_slot(&cx, &xml, &mut slots, &mut inst, 0, t, u, &mut warnings), None);
    assert!(inst.omitted.contains(&0));
    let mut available = Instances::default();
    let i = use_slot(&cx, &xml, &mut slots, &mut available, 0, t, u, &mut warnings).unwrap();
    assert_eq!(slots.texts[i].obj.plain_text(), "B");
}

#[test]
fn html_label_svg_uses_the_host_width_before_resolving_percentages() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="120">
        <defs><svg id="s" width="100" height="80"><foreignObject width="50%" height="100%">
        <div xmlns="http://www.w3.org/1999/xhtml">A</div></foreignObject></svg></defs>
        <use href="#s" width="200" height="80"/></svg>"##;
    let xml = roxmltree::Document::parse(svg).unwrap();
    let (_, slots) = prepare(svg, &xml, None, 96.0, &foreign_object::shown(&xml), &mut vec![]);
    assert!(slots.texts.iter().any(|t| t.marker == Rect::new(0.0, 0.0, 100.0, 80.0)));
}

#[test]
fn html_label_symbol_without_viewbox_uses_each_host_size() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
        <symbol id="s"><foreignObject width="100%" height="100%">
        <div xmlns="http://www.w3.org/1999/xhtml">A</div></foreignObject></symbol>
        <use href="#s" width="50" height="40"/><use href="#s" width="60%" height="50%"/></svg>"##;
    let xml = roxmltree::Document::parse(svg).unwrap();
    let (_, slots) = prepare(svg, &xml, None, 96.0, &foreign_object::shown(&xml), &mut vec![]);
    let frames: Vec<_> = slots.texts.iter().map(|t| t.marker).collect();
    for (w, h) in [(50.0, 40.0), (120.0, 60.0)] {
        assert!(frames.contains(&Rect::new(0.0, 0.0, w, h)), "{frames:?}");
    }
}

/// The texts [`prepare`] builds from `body` and how many times it read a `<textPath>`'s path.
fn prepared(body: &str) -> (usize, u64, Vec<String>) {
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400">{body}</svg>"#);
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let mut warnings = vec![];
    let before = TEXT_PATH_READS.get();
    let (_, slots) = prepare(&svg, &xml, None, 96.0, &[], &mut warnings);
    (slots.texts.len(), TEXT_PATH_READS.get() - before, warnings)
}

/// The text built for `<use>` elements is limited for each chunk of the SVG, and what goes past the limit of one
/// chunk needs free memory.
#[test]
#[cfg(not(target_family = "wasm"))]
fn more_text_is_built_for_uses_in_more_chunks() {
    use vectorcraft_doc::source::with_free;

    // Whether each of `works` fits after those before it, and the warnings.
    let takes = |chunks: u64, free: u64, works: [usize; 2]| {
        let mut warnings = vec![];
        let mut inst = Instances::default();
        let take = || works.map(|work| inst.takes(work, &mut warnings));
        let fit = with_free(Some(free), None, || chunks::with_at_least(chunks, || chunks::reading("<svg/>", take)));
        (fit, warnings)
    };
    let one = MAX_INSTANCE_WORK;
    for (chunks, free, limit) in [(1, 0, one), (2, u64::MAX, 2 * one)] {
        assert_eq!(takes(chunks, free, [1, limit - 1]), ([true, true], vec![]));
        let (fit, warnings) = takes(chunks, free, [limit + 1, 1]);
        assert_eq!((fit, warnings.len()), ([false, false], 1), "{warnings:?}");
        assert_ne!(warnings, [NO_ROOM_FOR_INSTANCES]);
    }
    // Without the memory for more, one chunk's limit holds, and the warning gives the memory as the reason.
    assert_eq!(takes(2, 0, [1, one - 1]), ([true, true], vec![]));
    assert_eq!(takes(2, 0, [one + 1, 1]), ([false, false], vec![NO_ROOM_FOR_INSTANCES.to_owned()]));
    assert!(crate::import::is_loss(NO_ROOM_FOR_INSTANCES));
}

/// A list of names full of hyphens is read a few times over, not once for each hyphen.
#[test]
fn names_full_of_hyphens_are_read_a_few_times() {
    let name = "a-".repeat(500);
    let list = format!("{name}, {name}b, {name}c");
    let before = LETTERS_READ.get();
    assert_eq!(listed_family(&list, None), Some((name, None)));
    let read = LETTERS_READ.get() - before;
    assert!((1..=4 * list.len() as u64).contains(&read), "{read} characters read of a list of {}", list.len());
}

/// A family name too long to copy onto every character is left out, quoted or not, first in its list
/// or later; the longest one allowed is kept.
#[test]
fn overlong_family_names_are_left_out() {
    let long = "A".repeat(MAX_FAMILY_BYTES + 1);
    let longest = &long[1..];
    let family = |v: &str| listed_family(v, None).map(|(family, _)| family);
    for name in [long.clone(), format!("'{long}'"), format!("\"{long}\"")] {
        assert_eq!(family(&name), None);
        assert_eq!(family(&format!("{name}, Inter")).as_deref(), Some("Inter"));
        // Only four names of a list are read.
        assert_eq!(family(&format!("{name}, {name}, {name}, Inter")).as_deref(), Some("Inter"));
        assert_eq!(family(&format!("{name}, {name}, {name}, {name}, Inter")), None);
        assert_eq!(family(&format!("Inter, {name}")).as_deref(), Some("Inter"));
    }
    assert_eq!(family(&format!("'{longest}'")).as_deref(), Some(longest));
    // The style that export gives beside the family is copied too.
    let face = |style: &str| exported_face(&format!("'Inter', 'Inter', '{style}', 400 normal")).map(|f| f.style);
    assert_eq!((face(&long), face(longest).as_deref()), (None, Some(longest)));
}

/// `font-feature-settings` values as CSS reads them: the last setting of a tag, and none of a value
/// with an item that isn't one, or of one too long to read again for each element that inherits it.
#[test]
fn font_feature_settings_are_read_as_css_reads_them() {
    let read = |v: &str| feature_settings(v).map(|s| s.into_iter().map(|(tag, value)| format!("{tag}={value}")).collect::<Vec<_>>().join(" "));
    for (value, settings) in [
        ("normal", Some("")),
        (" Initial ", Some("")),
        (r#""liga" 0, 'salt' 2"#, Some("liga=0 salt=2")),
        ("'case'", Some("case=1")),
        ("'case' ON, 'ss01' off", Some("case=1 ss01=0")),
        ("'liga' 1, 'liga' 0", Some("liga=0")),
        // A comma in a tag, and an escaped letter: `\69` is `i`.
        ("'a,bc' 1, 'liga' 0", Some("a,bc=1 liga=0")),
        (r"'l\69ga' 0, 'sa\lt' 2", Some("liga=0 salt=2")),
        ("", None),
        ("'liga' 0,", None),
        ("liga 0", None),
        ("'ligature' 0", None),
        ("'liga", None),
        ("'lig\u{e9}' 1", None),
        ("'salt' -1", None),
        ("'salt' 1.5", None),
        ("'salt' 1 2", None),
        ("'salt' 4294967296", None),
    ] {
        assert_eq!(read(value).as_deref(), settings, "{value}");
    }
    let long = |spaces: usize| format!("'case'{}", " ".repeat(spaces));
    assert_eq!(read(&long(MAX_SETTINGS_LEN - 6)).as_deref(), Some("case=1"));
    assert_eq!(read(&long(MAX_SETTINGS_LEN - 5)), None);
}

/// `font-variation-settings` values are read by the same rules, each with a number after its tag.
#[test]
fn font_variation_settings_are_read_as_css_reads_them() {
    let read = |v: &str| variation_settings(v).map(|s| s.into_iter().collect::<Vec<_>>());
    let set = |axes: &[(&str, f64)]| Some(axes.iter().map(|(tag, value)| (tag.to_string(), *value)).collect::<Vec<_>>());
    assert_eq!(read("normal"), set(&[]));
    assert_eq!(read(r"'A,B ' 1, 'w\67ht' 650.5"), set(&[("A,B ", 1.0), ("wght", 650.5)]));
    for value in ["'wght'", "'wght' heavy", "'wght' inf", "'wght' 1,", "'weight' 1"] {
        assert_eq!(read(value), None, "{value}");
    }
    assert_eq!(read(&format!("'wght' 1{}", " ".repeat(MAX_SETTINGS_LEN))), None);
}

/// A size has a unit that CSS knows, one that import doesn't read among them.
#[test]
fn a_font_size_is_a_number_with_a_css_unit() {
    for v in ["0", "12", ".5em", "1e1px", "+12PX", "150%", "2rem", "3cqmin", "4Q", "calc(1px + 1em)", "X-Large", "INHERIT"] {
        assert!(is_value("font-size", v), "{v}");
    }
    for v in ["", "1bogus", "1e", "1 px", "px", "%", "-1px", "1px%", "inf", "+inf%", "nan%", "12deg", "1px 2px"] {
        assert!(!is_value("font-size", v), "{v}");
    }
}

/// A paint opacity is a number or a percentage, kept from 0 to 1. A declaration with another value is no
/// declaration, so the one before it holds.
#[test]
fn a_paint_opacity_is_a_number_or_a_percentage() {
    for (v, opacity) in [("0.5", 0.5), (" 25% ", 0.25), ("2", 1.0), ("-1", 0.0), ("INITIAL", 1.0)] {
        assert_eq!(paint_opacity(v), Some(opacity), "{v}");
        assert!(is_value("fill-opacity", v) && is_value("stroke-opacity", v), "{v}");
    }
    for v in ["", "half", "5px", "nan", "bogus(0.5)"] {
        assert_eq!(paint_opacity(v), None, "{v}");
        assert!(!is_value("fill-opacity", v), "{v}");
    }
    for v in ["inherit", "unset"] {
        assert!(is_value("stroke-opacity", v), "{v}");
    }
}

/// The face a font name gives is looked up once for each weight, however many elements ask for it,
/// those a `<use>` shows in another font size, which makes a text of its own, included.
#[test]
fn a_font_name_is_looked_up_once_for_each_weight() {
    let lines: String = (1..=20).map(|i| format!(r#"<tspan x="0" y="{}" font-weight="{}">A</tspan>"#, i * 20, 400 + i % 2 * 300)).collect();
    let uses = r##"<use href="#t" font-size="20"/><use href="#t" font-size="30"/>"##;
    let before = NAMED_FACE_LOOKUPS.get();
    let (texts, _, warnings) = prepared(&format!(r#"<text id="t" font-family="Lookuptest-Bold">{lines}</text>{uses}"#));
    assert_eq!(texts, 3, "the text and one per <use>: {warnings:?}");
    assert_eq!(NAMED_FACE_LOOKUPS.get() - before, 2);
}

/// The style of a PostScript name follows the family, whose own name can hold hyphens.
#[test]
fn a_postscript_name_gives_the_style_after_the_family() {
    for (postscript, family, style) in [
        ("SourceSans3-Inline", "Source Sans 3", Some("Inline")),
        ("Two-Part-Skinny", "Two-Part", Some("Skinny")),
        ("Two-Part-Skinny-Slant", "two part", Some("Skinny-Slant")),
        ("Two-Part", "Two-Part", None),
        ("Two-", "Two", None),
        ("TwoMore-Skinny", "Two", None),
        ("-Skinny", "", None),
        ("Other-Skinny", "Two", None),
    ] {
        assert_eq!(postscript_style(postscript, family), style, "{postscript} {family}");
    }
}

/// Every `<use>` of a text on a path follows the path the text's own build read.
#[test]
fn uses_of_a_text_on_a_path_read_the_path_once() {
    let uses: String = (101..=150).map(|i| format!(r##"<use href="#t" font-size="{i}"/>"##)).collect();
    let (texts, reads, warnings) =
        prepared(&format!(r##"<defs><path id="p" d="M0 20L150 20"/><text id="t"><textPath href="#p">Path</textPath></text></defs>{uses}"##));
    assert_eq!(texts, 51, "the text and one per <use>: {warnings:?}");
    assert_eq!(reads, 1);
    // A path with no usable data is not read again either.
    let (texts, reads, _) = prepared(&format!(r##"<defs><text id="t"><textPath href="#none">Path</textPath></text></defs>{uses}"##));
    assert_eq!((texts, reads), (51, 1));
    // The path's pathLength is read with it.
    let (texts, reads, _) = prepared(&format!(
        r##"<defs><path id="p" d="M0 20L150 20" pathLength="10"/><text id="t"><textPath href="#p" startOffset="5">Path</textPath></text></defs>{uses}"##
    ));
    assert_eq!((texts, reads), (51, 1));
}

/// No text is built for a `<use>` that shows none, as its conditions or those of the text don't hold.
#[test]
fn a_use_of_a_text_that_does_not_show_builds_no_text() {
    for (text, used, texts) in [("en", "en", 2), ("de", "en", 1), ("en", "de", 1)] {
        let text = format!(r#"<defs><text id="t" systemLanguage="{text}">a</text></defs>"#);
        let shows = format!(r##"<use href="#t" font-size="30" systemLanguage="{used}"/>"##);
        for body in [format!("{text}{shows}"), format!(r#"{text}<clipPath id="c">{shows}</clipPath>"#)] {
            assert_eq!(prepared(&body).0, texts, "{body}");
        }
    }
}

/// The copies of groups with a text, with the namespaces they declare, stay within their limit, and an
/// SVG they would take past the limits on what usvg makes of it is written without them.
#[test]
fn copies_of_groups_with_text_stay_within_the_limits() {
    let written = |body: &str| {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400">{body}</svg>"#);
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let mut warnings = vec![];
        let (src, slots) = prepare(&svg, &xml, None, 96.0, &[], &mut warnings);
        (src.len() - svg.len(), slots.has_copies, warnings.iter().any(|w| w == copies::LIMIT))
    };
    let uses: String = (101..=140).map(|i| format!(r##"<use href="#g" font-size="{i}"/>"##)).collect();
    let uri = "u".repeat(100_000);
    let (added, copied, limited) = written(&format!(r##"<g xmlns:a="{uri}"><defs><g id="g"><text y="9">x</text></g></defs></g>{uses}"##));
    assert!(added < 2 * (1 << 20) && copied && limited, "{added} {copied} {limited}");

    // An icon of 401 elements, 1,000 times in a group shown once: some 800,000 elements, and 400,000 more in a copy.
    let icon = format!(r#"<g id="i">{}</g>"#, "<path/>".repeat(400));
    let icons = r##"<use href="#i"/>"##.repeat(1000);
    let (_, copied, limited) = written(&format!(r##"<defs>{icon}<g id="g"><text y="9">x</text>{icons}</g></defs><use href="#g" font-size="20"/>"##));
    assert_eq!((copied, limited), (false, true));
    // A `<use>` that nothing shows asks for no such copy, so the group that is shown keeps its own.
    let unused = r##"<symbol><use href="#g" font-size="30"/></symbol><g id="h"><text y="9">x</text></g>"##;
    let (_, copied, limited) =
        written(&format!(r##"<defs>{icon}<g id="g"><text y="9">x</text>{icons}</g>{unused}</defs><use href="#h" font-size="40"/>"##));
    assert_eq!((copied, limited), (true, false));
}

/// A `<use>` in a definition passes its properties on when something shown refers to the definition,
/// however it does.
#[test]
fn uses_in_definitions_that_show_pass_their_properties_on() {
    let copies = |body: &str| {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400"><defs><g id="g"><text y="9">x</text></g></defs>{body}</svg>"##
        );
        let xml = roxmltree::Document::parse(&svg).unwrap();
        prepare(&svg, &xml, None, 96.0, &[], &mut vec![]).1.has_copies
    };
    let shows = r##"<use href="#g" font-size="30"/>"##;
    let mask = format!(r#"<mask id="m">{shows}</mask>"#);
    let region = r#"<flowRegion><rect width="90" height="90"/></flowRegion>"#;
    for body in [
        format!(r##"<symbol id="s">{shows}</symbol><use href="#s"/>"##),
        format!(r##"<symbol id="s">{shows}</symbol><symbol id="r"><use href="#s"/></symbol><use href="#r"/>"##),
        format!(r##"{mask}<path mask="url(#m)"/>"##),
        format!(r##"{mask}<path style="mask:url( ' #m ' )"/>"##),
        format!(r##"{mask}<path style="fill:url(#n;mask:url(#m)"/>"##),
        format!(r##"{mask}<path style="/* was url(#n o */ mask:url(#m)"/>"##),
        format!(r##"<filter id="m"><feImage href="#s"/></filter><symbol><g id="s">{shows}</g></symbol><path filter="url (#m)"/>"##),
        // A link other than that of a `<use>` finds the last element with the id, also by its `xml:id`.
        format!(r##"<mask id="m"/>{mask}<path mask="url(#m)"/>"##),
        format!(r##"<mask xml:id="m">{shows}</mask><path mask="url(#m)"/>"##),
        format!(r##"<pattern id="p">{shows}</pattern><pattern id="q" href="#p"/><path fill="none" stroke="url(#q) red"/>"##),
        // A name that what is shown inherits from around it.
        format!(r##"<pattern id="p">{shows}</pattern><defs fill="url(#p)"><mask id="m"><path/></mask></defs><path mask="url(#m)"/>"##),
        // The paint of a span, and of a text usvg doesn't read.
        format!(r##"<pattern id="p">{shows}</pattern><text>a<tspan fill="url(#p)">b</tspan></text>"##),
        format!(r##"<pattern id="p">{shows}</pattern><flowRoot>{region}<flowPara fill="url(#p)">b</flowPara></flowRoot>"##),
        format!(r##"<pattern id="p">{shows}</pattern><flowRoot>{region}<flowDiv fill="url(#p)"><flowPara>b</flowPara></flowDiv></flowRoot>"##),
        // The first child of a switch whose conditions hold, also after a flowed text that is left out.
        format!(r#"<switch><g systemLanguage="de"/><o/>{shows}<g/></switch>"#),
        format!("<switch><flowRoot><flowPara>b</flowPara></flowRoot>{shows}</switch>"),
        // An attribute in another namespace is no condition.
        r##"<switch xmlns:m="urn:m"><use m:systemLanguage="de" href="#g" font-size="30"/><g/></switch>"##.to_string(),
        format!(r#"<g systemLanguage="de,en-US">{shows}</g>"#),
        // usvg looks at neither the conditions nor the `display` of a definition.
        format!(r##"<symbol id="s" systemLanguage="de" display="none">{shows}</symbol><use href="#s"/>"##),
        format!(r##"<mask id="m" systemLanguage="de" display="none">{shows}</mask><path mask="url(#m)"/>"##),
        // Of two important values usvg takes the first.
        format!(r#"<g style="display:inline!important;display:none!important">{shows}</g>"#),
    ] {
        assert!(copies(&body), "{body}");
    }
    for body in [
        format!(r#"<symbol id="s">{shows}</symbol>"#),
        format!(r##"<symbol id="s">{shows}</symbol><symbol><use href="#s"/></symbol>"##),
        mask.clone(),
        format!(r##"{mask}<defs><path mask="url(#m)"/></defs>"##),
        // In an element usvg doesn't read, also when a `<use>` links to it, and in one that shows nothing it holds.
        format!("<o><g>{shows}</g></o>"),
        format!(r#"<g xmlns:o="urn:o"><o:g>{shows}</o:g></g>"#),
        format!(r##"<o id="o">{shows}</o><use href="#o"/>"##),
        format!(r##"{mask}<o><path mask="url(#m)"/></o>"##),
        format!("<path>{shows}</path>"),
        format!("<text>a{shows}</text>"),
        format!("<use>{shows}</use>"),
        // The paint of what is in a text and is no span of it, or no first paragraph.
        format!(r##"<pattern id="p">{shows}</pattern><text>a<o fill="url(#p)">b</o></text>"##),
        format!(r##"<pattern id="p">{shows}</pattern><text>a<tspan>b<path fill="url(#p)"/></tspan></text>"##),
        // The paint of a span that isn't displayed: what it holds isn't either, whatever its own `display` is.
        format!(r##"<pattern id="p">{shows}</pattern><text>a<tspan display="none" fill="url(#p)"/></text>"##),
        format!(r##"<pattern id="p">{shows}</pattern><text>a<tspan style="display:none" fill="url(#p)"><a display="inline">b</a></tspan></text>"##),
        format!(r##"<pattern id="p">{shows}</pattern><text>a<tspan display="none"><tspan fill="url(#p)">b</tspan></tspan></text>"##),
        format!(r##"<pattern id="p">{shows}</pattern><flowRoot>{region}<o fill="url(#p)"/><flowPara>b</flowPara></flowRoot>"##),
        format!("<switch><g/>{shows}</switch>"),
        format!("<switch><flowRoot>{region}<flowPara>b</flowPara></flowRoot>{shows}</switch>"),
        // In an element whose conditions don't hold or that isn't displayed.
        format!(r#"<g systemLanguage="de">{shows}</g>"#),
        format!(r#"<g requiredExtensions="urn:o"><g>{shows}</g></g>"#),
        format!(r#"<g style="display:none">{shows}</g>"#),
        format!(r#"<g style="display:none!important;display:inline!important">{shows}</g>"#),
        format!(r##"<defs><g id="s" display="none">{shows}</g></defs><use href="#s"/>"##),
        format!(r#"<switch><g display="none">{shows}</g><g/></switch>"#),
        r##"<use href="#g" font-size="30" systemLanguage="de"/>"##.to_string(),
    ] {
        assert!(!copies(&body), "{body}");
    }
}

/// The languages of the runs [`prepare`] builds from `body`, text by text, and how many language
/// tags it read.
fn languages(body: &str) -> (Vec<Vec<Option<String>>>, u64) {
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400">{body}</svg>"#);
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let before = LANGUAGE_READS.get();
    let (_, slots) = prepare(&svg, &xml, None, 96.0, &[], &mut vec![]);
    let runs = slots.texts.iter().map(|t| t.obj.runs.iter().map(|r| r.style.language.clone()).collect()).collect();
    (runs, LANGUAGE_READS.get() - before)
}

/// A language tag is read once for all the text that inherits it, also one that names no language.
#[test]
fn an_inherited_language_is_read_once() {
    let german = Some("de-CH".to_string());
    let blank = " ".repeat(100);
    for (tag, language) in [(" de-CH ", german.clone()), (blank.as_str(), None)] {
        // The spans of a text.
        let spans = "<tspan>a</tspan>".repeat(20);
        assert_eq!(languages(&format!(r#"<g xml:lang="{tag}"><text>{spans}</text></g>"#)), (vec![vec![language.clone()]], 1), "{tag:?}");
        // The text nodes of flowed text, split by elements that hold no text.
        let nodes = "a<flowSpan/>".repeat(20);
        let region = r#"<flowRegion><rect width="100" height="50"/></flowRegion>"#;
        let flow = format!(r#"<flowRoot xml:lang="{tag}">{region}<flowPara>{nodes}</flowPara></flowRoot>"#);
        assert_eq!(languages(&flow), (vec![vec![language.clone()]], 1), "{tag:?}");
        // The `<use>` elements that show a text.
        let uses: String = (101..=120).map(|i| format!(r##"<use href="#t" font-size="{i}"/>"##)).collect();
        let (runs, reads) = languages(&format!(r#"<g xml:lang="{tag}"><defs><text id="t">a</text></defs>{uses}</g>"#));
        assert_eq!((runs, reads), (vec![vec![language]; 21], 1), "{tag:?}");
    }
    // Each element that sets a language is read by itself, and a `<use>` passes on its own.
    let (runs, reads) = languages(
        r##"<g xml:lang="de-CH"><defs><text id="t">a</text></defs><use href="#t" font-size="20" xml:lang="fr"/><use href="#t" font-size="30"/></g>"##,
    );
    assert_eq!((runs, reads), (vec![vec![german.clone()], vec![Some("fr".to_string())], vec![german]], 2));
}

/// How many times [`prepare`] walked the document's elements to find the element a
/// `<textPath>` names.
fn id_walks(body: &str) -> u64 {
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400">{body}</svg>"#);
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let before = ID_WALKS.get();
    prepare(&svg, &xml, None, 96.0, &[], &mut vec![]);
    ID_WALKS.get() - before
}

/// The texts on paths in one file find the elements they name through one walk of the document.
#[test]
fn text_paths_find_their_elements_in_one_walk() {
    let paths: String = (0..20).map(|i| format!(r#"<path id="p{i}" d="M0 {i}L150 {i}"/>"#)).collect();
    let texts: String = (0..20).map(|i| format!(r##"<text id="t{i}"><textPath href="#p{i}">Path</textPath></text>"##)).collect();
    assert_eq!(id_walks(&format!("<defs>{paths}</defs>{texts}")), 1);
    // Texts shown only through `<use>` elements share the walk, and a missing id needs no other.
    let uses: String = (0..20).map(|i| format!(r##"<use href="#t{i}" font-size="20"/>"##)).collect();
    let missing = r##"<text><textPath xlink:href="#none" xmlns:xlink="http://www.w3.org/1999/xlink">Path</textPath></text>"##;
    assert_eq!(id_walks(&format!("<defs>{paths}{texts}</defs>{uses}{missing}")), 1);
    // A file whose texts name no element is not walked.
    assert_eq!(id_walks(r#"<text>Plain</text><text><textPath path="M0 20L150 20">Inline</textPath></text>"#), 0);
    assert_eq!(id_walks(r#"<path id="p" d="M0 20L150 20"/><text><textPath href="p">No hash</textPath></text>"#), 0);
}

/// The document and warnings [`crate::import`] gives for `body`, with each `<textPath>`'s
/// element found through the map of ids or, with `linear`, by walking the document for each one.
fn imported(body: &str, linear: bool) -> (Document, Vec<String>) {
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="400">{body}</svg>"#);
    LINEAR_IDS.set(linear);
    let out = crate::import::import(&svg, &crate::ImportOptions::default(), crate::MAX_NODES);
    LINEAR_IDS.set(false);
    out.unwrap_or_else(|e| panic!("{e}"))
}

/// The text objects of `d`, in paint order.
fn text_objects(d: &Document) -> Vec<TextObject> {
    let mut v = vec![];
    d.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            v.push((**t).clone());
        }
    });
    v
}

/// The map of ids finds the element the document walk finds: the first element in document order
/// with the id, whatever it is.
#[test]
fn text_paths_find_the_element_a_document_walk_finds() {
    let cases = [
        // Several paths, one of them named twice, and shapes.
        r##"<defs><path id="a" d="M0 20L150 20"/><path id="b" d="M0 50C50 0 100 100 150 50" pathLength="10"/><path id="a" d="M0 80L150 80"/>
            <circle id="c" cx="200" cy="200" r="80"/><rect id="r" x="10" y="10" width="200" height="100" rx="5"/></defs>
            <text font-size="12"><textPath href="#a">First</textPath></text>
            <text font-size="12"><textPath xlink:href=" #b " startOffset="5">Second</textPath></text>
            <text font-size="12"><textPath href="#c" side="right">Circle</textPath></text>
            <text font-size="12"><textPath href="#r" startOffset="50%">Rect</textPath></text>"##,
        // A missing id, an empty one, and one without a `#`.
        r##"<path id="p" d="M0 20L150 20"/><text><textPath href="#none">Missing</textPath></text>
            <text><textPath href="#">Empty</textPath></text><text><textPath href="p">Bare</textPath></text>"##,
        // The first element with the id has no path; the later path is not used.
        r##"<g id="p"><path d="M0 20L150 20"/></g><path id="p" d="M0 80L150 80"/><text><textPath href="#p">Group</textPath></text>"##,
        // Ids on texts and groups, one of them named twice.
        r##"<g id="g"><text id="t"><textPath href="#t">Self</textPath></text></g><text id="g">Later</text><text><textPath href="#g">Group</textPath></text>"##,
        // Uses of texts on paths, and an inline path beside an href.
        r##"<defs><path id="p" d="M0 20L150 20"/><text id="t"><textPath href="#p">Used</textPath></text></defs>
            <use href="#t" font-size="30"/><use href="#t" y="40"/><text><textPath href="#p" path="M0 90L150 90">Inline</textPath></text>"##,
    ];
    for body in cases {
        let map = imported(body, false);
        assert_eq!(map, imported(body, true), "{body}");
        assert!(!text_objects(&map.0).is_empty(), "{body}");
    }
}

/// With two elements of one id, a `<textPath>` follows the first.
#[test]
fn a_text_path_follows_the_first_element_with_its_id() {
    let text = r##"<text font-size="12"><textPath href="#p">Path</textPath></text>"##;
    let first = text_objects(&imported(&format!(r#"<path id="p" d="M0 20L150 20"/><path id="p" d="M0 80L150 80"/>{text}"#), false).0);
    let only = text_objects(&imported(&format!(r#"<path id="p" d="M0 20L150 20"/><path id="q" d="M0 80L150 80"/>{text}"#), false).0);
    let second = text_objects(&imported(&format!(r#"<path id="q" d="M0 20L150 20"/><path id="p" d="M0 80L150 80"/>{text}"#), false).0);
    assert!(matches!(first[0].kind, TextKind::OnPath { .. }), "{:?}", first[0].kind);
    assert_eq!(first, only);
    assert_ne!(first, second);
    // A first element with no path leaves the text without one.
    let (doc, warnings) = imported(&format!(r#"<g id="p"/><path id="p" d="M0 80L150 80"/>{text}"#), false);
    assert!(!matches!(text_objects(&doc)[0].kind, TextKind::OnPath { .. }), "{warnings:?}");
}

/// Times importing a file with 20,000 paths and 2,000 texts on paths, finding each `<textPath>`'s
/// element through the map of ids and by walking the document for each one, after checking that
/// the two give the same document. Run it with
/// `cargo test --release -p vectorcraft-svg --lib text_path_lookup_timing -- --ignored --nocapture`.
#[test]
#[ignore = "timing; run by hand in a release build"]
fn text_path_lookup_timing() {
    let mut body = String::new();
    for i in 0..20_000 {
        let _ = write!(body, r#"<path id="p{i}" d="M0 {}L300 {}"/>"#, i % 400, i % 400);
        if i % 10 == 9 {
            let k = (i * 7919) % 20_000;
            let _ = write!(body, r##"<text font-size="8"><textPath href="#p{k}">L{i}</textPath></text>"##);
        }
    }
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400">{body}</svg>"#);
    let run = |linear: bool| {
        LINEAR_IDS.set(linear);
        let start = std::time::Instant::now();
        let out = crate::import::import(&svg, &crate::ImportOptions::default(), crate::MAX_NODES);
        let took = start.elapsed();
        LINEAR_IDS.set(false);
        (out.unwrap_or_else(|e| panic!("{e}")), took)
    };
    let (map, _) = run(false);
    let (walk, _) = run(true);
    assert_eq!(map, walk);
    assert_eq!(text_objects(&map.0).len(), 2_000);
    let (mut maps, mut walks) = (vec![], vec![]);
    for _ in 0..7 {
        walks.push(run(true).1);
        maps.push(run(false).1);
    }
    println!("walk per textPath: {walks:?}");
    println!("map of ids:        {maps:?}");
    walks.sort();
    maps.sort();
    println!("median: walk {:?}, map {:?}", walks[3], maps[3]);
}
