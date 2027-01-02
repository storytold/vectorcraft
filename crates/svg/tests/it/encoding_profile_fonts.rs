//! SVG Options → Encoding, SVG Profile and embedded fonts: UTF-16 and ISO 8859-1 files read
//! back, entity styling parses in usvg, SVG Tiny 1.2 has no filters, masks, symbols or style
//! sheets, and embedded fonts hold only the glyphs used where their licence allows it.

use craft_svg::tree::usvg;
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use skrifa::raw::TableProvider;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, Effect, Node, NodeKind, OpacityMask, Symbol, TextObject, TextRun};
use vectorcraft_svg::{Encoding, ExportOptions, Profile, Styling, compress_bytes, editing, export_full, import, text_of};
use vectorcraft_testkit::format::base64_decode;

fn add(d: &mut Document, mut n: Node) {
    n.id = d.alloc_id();
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, n).unwrap();
}

fn style(family: &str, font_style: &str) -> CharStyle {
    CharStyle { size: 24.0, font_family: family.into(), font_style: font_style.into(), fill: Paint::solid(Color::BLACK), ..CharStyle::default() }
}

fn text(at: Point, runs: &[(&str, CharStyle)]) -> Node {
    let mut t = TextObject::point(at, "", runs[0].1.clone());
    t.runs = runs.iter().map(|(s, st)| TextRun { text: (*s).into(), style: st.clone(), inline: None }).collect();
    Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(t)))
}

/// The line of type [`doc`] holds: Latin-1 characters and others the bundled fonts have.
const LINE: &str = "Grüße — 5 €";

/// A red square with a Chinese name, a Chinese title and a line of type ([`LINE`]).
fn doc() -> Document {
    let mut d = Document::new(300.0, 200.0);
    d.title = "Grüße 中文".into();
    let red = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0);
    let mut sq = Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), red);
    sq.name = Some("方块".into());
    add(&mut d, sq);
    add(&mut d, text(Point::new(20.0, 120.0), &[(LINE, style("Source Sans 3", "Regular"))]));
    d
}

fn plain(d: &Document) -> String {
    let mut out = String::new();
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            out.push_str(&t.plain_text());
        }
    });
    out
}

fn red_fill(d: &Document) -> bool {
    let mut red = false;
    d.walk(|n| red |= n.appearance.fill_paint() == Paint::solid(Color::rgb8(255, 0, 0)));
    red
}

#[test]
fn utf16_files_start_with_a_byte_order_mark_and_read_back() {
    let o = export_full(&doc(), &ExportOptions { encoding: Encoding::Utf16, ..Default::default() }, None);
    let bytes = o.bytes();
    assert_eq!(&bytes[..2], &[0xfe, 0xff], "big-endian byte order mark");
    assert_eq!(bytes.len(), 2 + 2 * o.svg.encode_utf16().count());
    let svg = text_of(&bytes).unwrap();
    assert!(svg.starts_with("<?xml version=\"1.0\" encoding=\"UTF-16\"?>"), "{svg}");
    assert!(svg.contains(LINE) && svg.contains("<title>Grüße 中文</title>"), "{svg}");
    let back = import(&svg).unwrap();
    assert_eq!(plain(&back), LINE);
    // Gzipped (SVGZ) too, and little-endian files from elsewhere.
    assert_eq!(text_of(&compress_bytes(&bytes)).unwrap(), svg);
    let le: Vec<u8> = [0xff, 0xfe].into_iter().chain(svg.encode_utf16().flat_map(u16::to_le_bytes)).collect();
    assert_eq!(text_of(&le).unwrap(), svg);
    assert!(text_of(&[0xfe, 0xff, 0xd8]).is_err(), "odd UTF-16 is refused");
}

#[test]
fn latin1_files_write_other_characters_as_references() {
    let d = doc();
    for (minify, styling) in [(false, Styling::PresentationAttributes), (true, Styling::StyleEntities)] {
        let o = export_full(
            &d,
            &ExportOptions { encoding: Encoding::Latin1, minify, styling, preserve_editing: true, ..Default::default() },
            Some(b"native"),
        );
        let bytes = o.bytes();
        // The declaration names the encoding even minified; ü is one byte, € and 中 references.
        assert!(bytes.starts_with(b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>"), "{}", o.svg);
        assert!(bytes.windows(4).any(|w| w == b"Gr\xfc\xdf"), "{}", o.svg);
        assert!(o.svg.contains("&#x2014; 5 &#x20AC;") && o.svg.contains("&#x4E2D;&#x6587;"), "{}", o.svg);
        assert!(o.svg.chars().all(|c| u32::from(c) < 0x100), "{}", o.svg);
        let svg = text_of(&bytes).unwrap();
        assert_eq!(svg, o.svg);
        let back = import(&svg).unwrap();
        assert_eq!(plain(&back), LINE, "{minify}");
        assert!(red_fill(&back));
        // usvg reads the entities (and their references) too.
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
        assert!(tree.root().has_children());
        // The editing data's hash covers the file as written.
        assert!(editing(&svg).unwrap().intact, "{minify}");
    }
}

#[test]
fn style_entities_parse_in_usvg() {
    let o = export_full(&doc(), &ExportOptions { styling: Styling::StyleEntities, ..Default::default() }, None);
    assert!(o.svg.contains("<!ENTITY st1 ") && o.svg.contains("style=\"&st1;\""), "{}", o.svg);
    let tree = usvg::Tree::from_str(&o.svg, &usvg::Options::default()).unwrap();
    let mut red = false;
    fn walk(g: &usvg::Group, red: &mut bool) {
        for n in g.children() {
            match n {
                usvg::Node::Path(p) => {
                    *red |= matches!(p.fill().map(|f| f.paint()), Some(usvg::Paint::Color(c)) if (c.red, c.green, c.blue) == (255, 0, 0))
                }
                usvg::Node::Group(g) => walk(g, red),
                _ => {}
            }
        }
    }
    walk(tree.root(), &mut red);
    assert!(red, "the entity's fill reached usvg: {}", o.svg);
}

#[test]
fn tiny_has_no_filters_masks_symbols_or_style_sheets() {
    let mut d = Document::new(300.0, 200.0);
    let fill = |r, g, b| Appearance::basic(Paint::solid(Color::rgb8(r, g, b)), Paint::None, 0.0);
    // A shadowed square, a masked one in Multiply, a symbol instance and an outside stroke.
    let mut a = Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), fill(255, 0, 0));
    a.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
    add(&mut d, a);
    let mut b = Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(80.0, 10.0, 130.0, 60.0)), fill(0, 0, 255));
    b.blend = BlendMode::Multiply;
    b.extras_mut().mask =
        Some(Box::new(OpacityMask::new(Node::path(d.alloc_id(), shapes::ellipse(Rect::new(80.0, 10.0, 130.0, 60.0)), fill(255, 255, 255)), true)));
    add(&mut d, b);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-5.0, -5.0, 5.0, 5.0)), fill(0, 128, 0));
    d.symbols.push(Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(art) });
    add(&mut d, Node::new(vectorcraft_doc::NodeId(0), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((200.0, 30.0)) }));
    let mut c = Node::path(
        vectorcraft_doc::NodeId(0),
        shapes::rectangle(Rect::new(150.0, 100.0, 250.0, 150.0)),
        Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 6.0),
    );
    if let Some(vectorcraft_doc::AppearanceItem::Stroke(s)) = c.appearance.items.get_mut(1) {
        s.align = vectorcraft_doc::StrokeAlign::Outside;
    }
    add(&mut d, c);
    let full = export_full(&d, &ExportOptions { styling: Styling::InternalCss, ..Default::default() }, None).svg;
    assert!(full.contains("<filter") && full.contains("<mask") && full.contains("<symbol") && full.contains("<style>"), "{full}");
    let o =
        export_full(&d, &ExportOptions { styling: Styling::InternalCss, profile: Profile::Tiny12, embed_fonts: true, ..Default::default() }, None);
    let svg = &o.svg;
    assert!(svg.contains("version=\"1.2\" baseProfile=\"tiny\""), "{svg}");
    for gone in ["<filter", "<mask", "<symbol", "<style", "style=", "class=", "mix-blend-mode"] {
        assert!(!svg.contains(gone), "{gone}: {svg}");
    }
    assert!(svg.contains("clip-rule=\"evenodd\""), "the outside stroke is clipped outside the shape: {svg}");
    for w in ["filters", "masks", "style sheets"] {
        assert!(o.warnings.iter().any(|x| x.contains(w)), "{w}: {:?}", o.warnings);
    }
    let back = import(svg).unwrap();
    assert!(red_fill(&back));
    assert!(back.symbols.is_empty(), "the instance came back as art");
}

/// Clipping paths, patterns and type on a path stay in an SVG Tiny 1.2 file as SVG 1.1 writes
/// them, each kind with one warning, and other art gives none of these warnings.
#[test]
fn tiny_warns_about_clipping_paths_patterns_and_type_on_a_path() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
    use vectorcraft_doc::{NodeId, PatternDef, StrokeAlign, TextKind};
    let basic = |fill: Paint, stroke: Paint| Appearance::basic(fill, stroke, 6.0);
    let square = |at: f64, ap: Appearance| Node::path(NodeId(0), shapes::rectangle(Rect::new(at, at, at + 40.0, at + 40.0)), ap);
    let black = || Paint::solid(Color::BLACK);
    let clipped = |d: &mut Document| {
        let (mut clip, mut art) = (square(10.0, basic(Paint::None, Paint::None)), square(30.0, basic(black(), Paint::None)));
        (clip.id, art.id) = (d.alloc_id(), d.alloc_id());
        add(d, Node::new(NodeId(0), NodeKind::Group { children: vec![clip.into(), art.into()], clip: true }));
    };
    let aligned = |align: StrokeAlign| {
        move |d: &mut Document| {
            let mut n = square(10.0, basic(Paint::None, black()));
            n.appearance.stroke_mut().unwrap().align = align;
            add(d, n);
        }
    };
    let conic = |d: &mut Document| {
        let gradient = Gradient { kind: GradientKind::Conic, ..Gradient::default() };
        add(d, square(10.0, basic(Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::None)));
    };
    let patterned = |d: &mut Document| {
        let mut tile = square(0.0, basic(black(), Paint::None));
        tile.id = d.alloc_id();
        d.patterns.push(PatternDef::new("Tiles", vec![tile.into()]));
        for at in [10.0, 80.0] {
            add(d, square(at, basic(Paint::Pattern { pattern: "Tiles".into(), xf: Affine::translate((at, 0.0)) }, Paint::None)));
        }
    };
    let on_path = |d: &mut Document| {
        let mut n = text(Point::new(0.0, 0.0), &[("Path", style("Source Sans 3", "Regular"))]);
        if let NodeKind::Text(t) = &mut n.kind {
            t.kind = TextKind::OnPath { path: shapes::line(Point::new(10.0, 50.0), Point::new(200.0, 90.0)), start: 0.0, end: None };
        }
        add(d, n);
    };
    let plain = |d: &mut Document| {
        add(d, square(10.0, basic(black(), black())));
        add(d, text(Point::new(20.0, 120.0), &[("Line", style("Source Sans 3", "Regular"))]));
    };
    let (inside, outside) = (aligned(StrokeAlign::Inside), aligned(StrokeAlign::Outside));
    type Build<'a> = &'a dyn Fn(&mut Document);
    let cases: [(&str, Build, &str, &[&str]); 7] = [
        ("a clip group", &clipped, "<clipPath", &["clipping paths"]),
        ("an inside stroke", &inside, "<clipPath", &["clipping paths"]),
        ("an outside stroke", &outside, "<clipPath", &["clipping paths"]),
        ("a conic gradient", &conic, "<clipPath", &["clipping paths"]),
        ("two pattern fills", &patterned, "<pattern", &["patterns"]),
        ("type on a path", &on_path, "<textPath xlink:href=", &["type on a path"]),
        ("a square and a line of type", &plain, "<text", &[]),
    ];
    for (what, build, tag, kinds) in cases {
        let mut d = Document::new(300.0, 200.0);
        build(&mut d);
        let tiny = export_full(&d, &ExportOptions { profile: Profile::Tiny12, ..Default::default() }, None);
        assert!(tiny.svg.contains(tag), "{what}: {}", tiny.svg);
        let missing = |w: &String| Some(w.strip_prefix("SVG Tiny 1.2 has no ")?.split(':').next()?.to_string());
        assert_eq!(tiny.warnings.iter().filter_map(missing).collect::<Vec<_>>(), kinds, "{what}");
        let full = export_full(&d, &ExportOptions::default(), None);
        assert!(!full.warnings.iter().any(|w| w.contains("SVG Tiny")), "{what}: {:?}", full.warnings);
    }
}

/// The fonts a file embeds: (font-family, weight, the font file).
fn embedded(svg: &str) -> Vec<(String, u16, Vec<u8>)> {
    let css = svg.replace("&quot;", "\"");
    css.split("@font-face{")
        .skip(1)
        .map(|r| {
            let field = |k: &str| r.split(&format!("{k}:")).nth(1).unwrap().split(';').next().unwrap().to_string();
            let data = r.split("base64,").nth(1).unwrap().split(')').next().unwrap();
            (field("font-family"), field("font-weight").parse().unwrap(), base64_decode(data).unwrap())
        })
        .collect()
}

#[test]
fn embedded_fonts_hold_only_the_glyphs_used() {
    let mut d = Document::new(300.0, 200.0);
    add(&mut d, text(Point::new(20.0, 60.0), &[("Hello ", style("Source Sans 3", "Regular")), ("Bold", style("Source Sans 3", "Semibold"))]));
    let svg = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None).svg;
    let fonts = embedded(&svg);
    assert_eq!(fonts.iter().map(|f| (f.0.as_str(), f.1)).collect::<Vec<_>>(), [("\"Source Sans 3\"", 400), ("\"Source Sans 3\"", 600)], "{svg}");
    assert!(svg.contains("font-weight=\"600\"") && svg.contains("format(&quot;truetype&quot;)"), "{svg}");
    for (_, w, data) in &fonts {
        let f = skrifa::FontRef::new(data).unwrap();
        let cmap = f.cmap().unwrap();
        let want: &[char] = if *w == 400 { &['H', 'e', 'l', 'o', ' '] } else { &['B', 'o', 'l', 'd'] };
        assert!(want.iter().all(|c| cmap.map_codepoint(*c).is_some()), "{w}");
        assert!(cmap.map_codepoint('x').is_none(), "{w}: unused characters are left out");
        // .notdef and the characters' own glyphs.
        let unique = want.iter().collect::<std::collections::BTreeSet<_>>().len();
        assert_eq!(f.maxp().unwrap().num_glyphs() as usize, unique + 1, "{w}");
    }
    // The weights read back as the styles.
    let back = import(&svg).unwrap();
    let mut styles = vec![];
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            styles.extend(t.runs.iter().map(|r| r.style.font_style.to_ascii_lowercase()));
        }
    });
    assert_eq!(styles, ["regular", "semibold"]);
    // Without the option, or with outlined text, nothing is embedded.
    assert!(!export_full(&d, &ExportOptions::default(), None).svg.contains("@font-face"));
    assert!(!export_full(&d, &ExportOptions { embed_fonts: true, outline_text: true, ..Default::default() }, None).svg.contains("@font-face"));
}

/// Type in a font whose only character table is a Mac Roman one is written in that font, and the
/// copy the file carries has a Unicode table, which browsers need, also when it is a whole one.
#[test]
fn a_mac_roman_font_embedded_whole_has_a_unicode_table() {
    use skrifa::MetadataProvider;
    use vectorcraft_text::test_fonts::{MacTables, mac_family, mac_font, with_fs_type};
    let family = mac_family(MacTables::RomanFormat6);
    let db = vectorcraft_text::FontDb::global();
    // It may be embedded, and not as a subset.
    assert_eq!(db.add_font(with_fs_type(mac_font(MacTables::RomanFormat6).unwrap(), 0x0100).unwrap()), 1);
    let mut d = Document::new(300.0, 200.0);
    add(&mut d, text(Point::new(20.0, 60.0), &[("HORSE é", style(family, "Regular"))]));
    let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    let fonts = embedded(&o.svg);
    assert_eq!(fonts.iter().map(|f| f.0.clone()).collect::<Vec<_>>(), [format!("\"{family}\"")], "{:?}", o.warnings);
    let charmap = skrifa::FontRef::new(&fonts[0].2).unwrap().charmap();
    let face = db.face(family, "Regular").unwrap();
    for c in ['H', 'O', 'R', 'S', 'E', ' ', 'é', 'z'] {
        assert_eq!(charmap.map(c).map(|g| g.to_u32()), Some(face.glyph_for(c)), "{c:?}");
    }
}

/// Embedded fonts keep the parts of decomposed letters and each letter formed during composition.
#[test]
fn an_embedded_font_has_the_composed_letters_it_draws() {
    use skrifa::MetadataProvider;
    const FAMILY: &str = "Composed Embedding Test";
    const DECOMPOSED_FAMILY: &str = "Decomposed Embedding Test";
    let font = vectorcraft_text::test_fonts::limited_font(FAMILY, "ComposedEmbeddingTest-Regular", "eéêẹệx").unwrap();
    let decomposed = vectorcraft_text::test_fonts::limited_font(DECOMPOSED_FAMILY, "DecomposedEmbeddingTest-Regular", "eéêẹệ\u{301}\u{302}").unwrap();
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
    assert_eq!(vectorcraft_text::FontDb::global().add_font(decomposed), 1);
    let mut d = Document::new(300.0, 200.0);
    add(&mut d, text(Point::new(20.0, 60.0), &[("xe\u{301}e\u{302}\u{323}", style(FAMILY, "Regular"))]));
    add(&mut d, text(Point::new(20.0, 90.0), &[("ê\u{323}e\u{301}", style(DECOMPOSED_FAMILY, "Regular"))]));
    let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    let fonts = embedded(&o.svg);
    assert_eq!(
        fonts.iter().map(|f| f.0.clone()).collect::<Vec<_>>(),
        [format!("\"{FAMILY}\""), format!("\"{DECOMPOSED_FAMILY}\"")],
        "{:?}",
        o.warnings
    );
    let charmap = skrifa::FontRef::new(&fonts[0].2).unwrap().charmap();
    let mapped: String = "eéêẹệx".chars().filter(|c| charmap.map(*c).is_some()).collect();
    assert_eq!(mapped, "eéẹệx", "the characters used, the composed letters and ẹ, which ệ is composed from");
    let charmap = skrifa::FontRef::new(&fonts[1].2).unwrap().charmap();
    let mapped: String = "eéêẹệ\u{301}\u{302}\u{323}".chars().filter(|c| charmap.map(*c).is_some()).collect();
    assert_eq!(mapped, "eéêẹệ\u{301}\u{302}", "the typed characters, their parts, and the composed letters");
}

/// The fallback face for e with two accents composes é on the way. Its rule leaves é to the face that
/// the typed é is written in.
#[test]
fn a_composed_letter_does_not_take_a_character_from_another_face() {
    const FAMILY: &str = "Composed Range Test";
    let font = vectorcraft_text::test_fonts::limited_font(FAMILY, "ComposedRangeTest-Regular", "é").unwrap();
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
    let mut d = Document::new(300.0, 200.0);
    add(&mut d, text(Point::new(20.0, 60.0), &[("ée\u{301}\u{304}", style(FAMILY, "Regular"))]));
    let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    let ranges: Vec<&str> = o.svg.split("unicode-range:").skip(1).filter_map(|rule| rule.split('}').next()).collect();
    assert_eq!(ranges, ["U+E9", "U+65,U+301,U+304"], "{:?}", o.warnings);
}

/// The warnings of an export about fonts without any of their characters.
fn lacking_warnings(o: &vectorcraft_svg::Output) -> Vec<&str> {
    o.warnings.iter().map(String::as_str).filter(|w| w.contains("none of the characters")).collect()
}

/// A font that has none of the characters it is used for is left out of the file, whatever its license
/// allows, and a warning says so once. One that has some of them is embedded.
#[test]
fn a_font_with_none_of_its_characters_is_left_out_of_the_file() {
    use vectorcraft_text::test_fonts::{VARIABLE_FAMILY, limited_font, variable_font, with_fs_type};
    const SUBSET: &str = "Lacking Subset Test";
    const WHOLE: &str = "Lacking Whole Test";
    let db = vectorcraft_text::FontDb::global();
    assert_eq!(db.add_font(limited_font(SUBSET, "LackingSubsetTest-Regular", "x").unwrap()), 1);
    assert_eq!(db.add_font(with_fs_type(limited_font(WHOLE, "LackingWholeTest-Regular", "x").unwrap(), 0x0100).unwrap()), 1);
    db.add_font(variable_font().unwrap());
    // A font with a glyph for a zero width space.
    const HIDDEN: &str = "Hidden Character Test";
    let hidden = vectorcraft_text::test_fonts::remapped_source_sans(HIDDEN, "HiddenCharacterTest-Regular", &[('x', 'x'), ('\u{200b}', 'x')]);
    assert_eq!(db.add_font(hidden.unwrap()), 1);
    let embed = ExportOptions { embed_fonts: true, ..Default::default() };
    for (family, font_style, typed, fonts, warned) in [
        (SUBSET, "Regular", "\u{10fffd}", 0, true),
        (WHOLE, "Regular", "\u{10fffd}", 0, true),
        (VARIABLE_FAMILY, "Bold", "\u{10fffd}", 0, true),
        (SUBSET, "Regular", "x\u{10fffd}", 1, false),
        (WHOLE, "Regular", "x\u{10fffd}", 1, false),
        // No font draws a tab or a soft return.
        (SUBSET, "Regular", "\t", 0, false),
        (SUBSET, "Regular", "\u{2028}", 0, false),
        // A zero width space shows nothing, also in a font that has a glyph for it.
        (HIDDEN, "Regular", "\u{200b}", 0, false),
        (HIDDEN, "Regular", "x\u{200b}", 1, false),
    ] {
        let mut d = Document::new(300.0, 200.0);
        for y in [60.0, 120.0] {
            add(&mut d, text(Point::new(20.0, y), &[(typed, style(family, font_style))]));
        }
        let o = export_full(&d, &embed, None);
        let case = format!("{family} {typed:?}: {:?} {:?}", o.warnings, o.setting_notes);
        assert!(matches!(typed, "\t" | "\u{2028}" | "\u{200b}") || o.svg.contains("<text"), "{case}");
        assert_eq!(embedded(&o.svg).len(), fonts, "{case}");
        let warning = format!("the font {family} {font_style} has none of the characters it is used for: viewers show its type in their own fonts");
        assert_eq!(lacking_warnings(&o), if warned { vec![warning.as_str()] } else { vec![] }, "{case}");
        // Only a font that is in the file can be embedded whole.
        assert_eq!(o.setting_notes.iter().any(|n| n.contains("is embedded whole")), family == WHOLE && fonts == 1, "{case}");
    }
}

/// Set right to left, `(` is drawn with the font's glyph for `)`. A font that has only `)` stays in the
/// file when it is embedded whole. A subset has no mirrored forms, so the type is outlined for it.
#[test]
fn a_font_with_only_the_mirrored_bracket_is_embedded_for_right_to_left_type() {
    use vectorcraft_text::test_fonts::{limited_font, with_fs_type};
    for (family, postscript, fs_type, whole) in
        [("Mirror Whole Test", "MirrorWholeTest-Regular", 0x0100, true), ("Mirror Subset Test", "MirrorSubsetTest-Regular", 0, false)]
    {
        let font = with_fs_type(limited_font(family, postscript, ")").unwrap(), fs_type).unwrap();
        assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
        let mut t = TextObject::point(Point::new(60.0, 60.0), "(", style(family, "Regular"));
        t.para.direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
        t.para.composer = vectorcraft_doc::Composer::EveryLine;
        let mut d = Document::new(300.0, 200.0);
        add(&mut d, Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(t))));
        let export = |d: &Document| export_full(d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
        let o = export(&d);
        assert_eq!(o.svg.contains("<text"), whole, "{family}: {:?}: {}", o.warnings, o.svg);
        assert_eq!(embedded(&o.svg).len(), usize::from(whole), "{family}: {:?}", o.warnings);
        assert!(lacking_warnings(&o).is_empty(), "{family}: {:?}", o.warnings);
        // Beside a character that no font has, which a viewer draws in a font of its own, it is outlined.
        let mut mixed = TextObject::point(Point::new(60.0, 60.0), "(\u{10fffd}", style(family, "Regular"));
        mixed.para.direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
        mixed.para.composer = vectorcraft_doc::Composer::EveryLine;
        let mut lacking = Document::new(300.0, 200.0);
        add(&mut lacking, Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(mixed))));
        let o = export(&lacking);
        assert!(!o.svg.contains("<text") && embedded(&o.svg).is_empty(), "{family}: {:?}: {}", o.warnings, o.svg);
        // Beside a font that draws other characters of the family, the range has the bracket with the glyph.
        add(&mut d, text(Point::new(20.0, 120.0), &[("é", style(family, "Regular"))]));
        let o = export(&d);
        assert_eq!(o.svg.contains("unicode-range:U+28-29}"), whole, "{family}: {:?}", o.warnings);
        if whole {
            // The accent sends the left-to-right bracket to a fallback face that also claims `)`.
            let mut t = TextObject::point(Point::new(20.0, 160.0), ")\u{301}", style(family, "Regular"));
            t.para.direction = Some(vectorcraft_doc::ParaDirection::LeftToRight);
            add(&mut d, Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(t))));
            let o = export(&d);
            assert!(o.svg.contains("unicode-range:U+28-29}"), "{family}: {:?}", o.warnings);
            assert!(o.warnings.iter().any(|w| w.contains("share characters")), "{family}: {:?}", o.warnings);
        }
    }
}

/// An inline graphic is no character of its font, also where the font has a glyph for U+FFFC: the font
/// is left out of the file without a warning, and with one when it lacks the other characters.
#[test]
fn a_font_of_an_inline_graphic_alone_is_left_out_of_the_file() {
    const FAMILY: &str = "Inline Graphic Test";
    let mapping = [('x', 'x'), (vectorcraft_doc::text::INLINE_CHAR, 'o')];
    let font = vectorcraft_text::test_fonts::remapped_source_sans(FAMILY, "InlineGraphicTest-Regular", &mapping).unwrap();
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
    for (typed, fonts, warnings) in [("", 0, 0), ("x", 1, 0), ("\u{10fffd}", 0, 1)] {
        let mut d = Document::new(300.0, 200.0);
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let art = Node::path(vectorcraft_doc::NodeId(1), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
        let mut t = TextObject::point(Point::new(20.0, 80.0), typed, style(FAMILY, "Regular"));
        let inline = Some(vectorcraft_doc::InlineArt::new("Square"));
        t.runs.push(TextRun { text: vectorcraft_doc::text::INLINE_CHAR.to_string(), style: style(FAMILY, "Regular"), inline });
        add(&mut d, Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(t))));
        let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
        assert_eq!(embedded(&o.svg).len(), fonts, "{typed:?}: {:?}", o.warnings);
        assert_eq!(lacking_warnings(&o).len(), warnings, "{typed:?}: {:?}", o.warnings);
    }
}

/// Where a font has none of its characters, the one that draws the others is the only one of its name
/// in the file, and its rule is not limited to a range.
#[test]
fn a_font_left_out_for_its_characters_takes_no_range_from_another() {
    const FAMILY: &str = "Lacking Range Test";
    let font = vectorcraft_text::test_fonts::limited_font(FAMILY, "LackingRangeTest-Regular", "x").unwrap();
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
    for (typed, ranges) in [("é\u{10fffd}", vec![]), ("éx", vec!["U+E9", "U+78"])] {
        let mut d = Document::new(300.0, 200.0);
        add(&mut d, text(Point::new(20.0, 60.0), &[(typed, style(FAMILY, "Regular"))]));
        let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
        let names: Vec<String> = embedded(&o.svg).into_iter().map(|f| f.0).collect();
        assert_eq!(names, vec![format!("\"{FAMILY}\""); ranges.len().max(1)], "{typed:?}: {:?}", o.warnings);
        let written: Vec<&str> = o.svg.split("unicode-range:").skip(1).filter_map(|rule| rule.split('}').next()).collect();
        assert_eq!(written, ranges, "{typed:?}: {:?}", o.warnings);
        assert_eq!(lacking_warnings(&o).len(), usize::from(ranges.is_empty()), "{typed:?}: {:?}", o.warnings);
    }
}

/// Where two fonts draw a list marker, each is in the file for the characters it draws: the type's own font
/// for the number and another for the period, or the other way round.
#[test]
fn each_font_of_a_list_marker_is_embedded_for_its_characters() {
    use vectorcraft_doc::text::{ListAlign, NumberStyle, ParaList};
    let numbers = ParaList::numbered(NumberStyle::Arabic);
    let letters = ParaList::numbered(NumberStyle::LowerLetters);
    let right = ParaList { align: ListAlign::Right, ..numbers };
    for (i, (characters, typed, list, all_caps, expected)) in [
        ("1x", "x", numbers, false, ["U+2E", "U+31,U+78"]),
        ("1x", "x", right, false, ["U+2E", "U+31,U+78"]),
        (".", "1", numbers, false, ["U+2E", "U+31"]),
        ("AX", "x", letters, true, ["U+2E", "U+41,U+58"]),
    ]
    .into_iter()
    .enumerate()
    {
        let family = format!("Marker Part Test {i}");
        let font = vectorcraft_text::test_fonts::limited_font(&family, &format!("MarkerPartTest{i}-Regular"), characters).unwrap();
        assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
        let mut t = TextObject::point(Point::new(20.0, 60.0), typed, CharStyle { all_caps, ..style(&family, "Regular") });
        t.para.list = Some(list);
        let mut d = Document::new(300.0, 200.0);
        add(&mut d, Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(t))));
        let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
        let case = format!("{characters:?} {typed:?} {list:?}: {:?}", o.warnings);
        assert!(o.svg.contains("<text"), "{case}");
        let mut ranges: Vec<&str> = o.svg.split("unicode-range:").skip(1).filter_map(|rule| rule.split('}').next()).collect();
        ranges.sort_unstable();
        assert_eq!(ranges, expected, "{case}");
        assert_eq!(embedded(&o.svg).len(), 2, "{case}");
        assert!(!o.warnings.iter().any(|w| w.contains("share characters") || w.contains("none of the characters")), "{case}");
    }
}

/// A named instance of a variable font embeds as a static font of that instance: the variable
/// file would show its default instance in browsers (#296).
#[test]
fn variable_font_instances_embed_as_themselves() {
    use vectorcraft_text::test_fonts::{VARIABLE_FAMILY, variable_font};
    let db = vectorcraft_text::FontDb::global();
    db.add_font(variable_font().unwrap());
    let mut d = Document::new(300.0, 200.0);
    add(&mut d, text(Point::new(20.0, 60.0), &[("ll", style(VARIABLE_FAMILY, "Regular")), ("ll", style(VARIABLE_FAMILY, "Bold"))]));
    let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    let fonts = embedded(&o.svg);
    assert_eq!(fonts.iter().map(|f| f.1).collect::<Vec<_>>(), [400, 700], "{:?}", o.warnings);
    let mut advances = vec![];
    for ((_, w, data), style) in fonts.iter().zip(["Regular", "Bold"]) {
        let f = skrifa::FontRef::new(data).unwrap();
        assert!(f.fvar().is_err() && f.gvar().is_err(), "{w}: a static font");
        let gid = f.cmap().unwrap().map_codepoint('l').unwrap();
        let adv = f.hmtx().unwrap().advance(gid).unwrap();
        let face = db.face(VARIABLE_FAMILY, style).unwrap();
        assert_eq!(f64::from(adv), face.advance(face.glyph_for('l')).round(), "{style}");
        advances.push(adv);
    }
    assert!(advances[1] > advances[0], "{advances:?}");
}

/// Variable Font settings are written as `font-variation-settings`, with the `wght` setting as the
/// weight and the `wdth` setting as the width; the font embeds as a static font at the settings,
/// and the settings read back. A named instance whose width type doesn't write (Condensed) embeds
/// under its own name.
#[test]
fn variable_font_settings_are_written_embedded_and_read_back() {
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY as FAMILY, two_axis_font};
    let db = vectorcraft_text::FontDb::global();
    db.add_font(two_axis_font().unwrap());
    let set = [("wdth".to_string(), 90.0), ("wght".to_string(), 650.0)].into_iter().collect::<std::collections::BTreeMap<_, _>>();
    let varied = CharStyle { font_axes: set.clone(), ..style(FAMILY, "Regular") };
    let mut d = Document::new(300.0, 200.0);
    add(&mut d, text(Point::new(20.0, 60.0), &[("ll", style(FAMILY, "Regular")), ("ll", varied.clone())]));
    let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    assert!(o.svg.contains("font-variation-settings:&quot;wdth&quot; 90, &quot;wght&quot; 650"), "{}", o.svg);
    assert!(o.svg.contains("font-weight=\"650\"") && o.svg.contains("font-stretch=\"90%\""), "{}", o.svg);
    let fonts = embedded(&o.svg);
    assert_eq!(fonts.iter().map(|f| f.1).collect::<Vec<_>>(), [400, 650], "{:?}", o.warnings);
    assert!(o.svg.contains("font-style:normal;font-stretch:90%;src:"), "{}", o.svg);
    assert!(o.warnings.is_empty(), "{:?}", o.warnings);
    // The Condensed instance and Regular: one weight and style, the same characters.
    let mut same = Document::new(300.0, 200.0);
    add(&mut same, text(Point::new(20.0, 60.0), &[("ll", style(FAMILY, "Regular")), ("ll", style(FAMILY, "Condensed"))]));
    let two = export_full(&same, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    let families: Vec<String> = embedded(&two.svg).into_iter().map(|f| f.0).collect();
    assert_eq!(families, [format!("\"{FAMILY}\""), "\"BiaxtestSans-Condensed\"".to_string()], "{}", two.svg);
    assert!(two.warnings.is_empty(), "{:?}", two.warnings);
    let face = db.style_face(&varied).unwrap();
    let f = skrifa::FontRef::new(&fonts[1].2).unwrap();
    assert!(f.fvar().is_err() && f.gvar().is_err(), "a static font");
    let adv = f.hmtx().unwrap().advance(f.cmap().unwrap().map_codepoint('l').unwrap()).unwrap();
    assert_eq!(f64::from(adv), face.advance(face.glyph_for('l')).round());
    let regular = db.face(FAMILY, "Regular").unwrap();
    assert!(f64::from(adv) > regular.advance(regular.glyph_for('l')) + 5.0, "the instance's own glyphs");
    // Read back: the settings, on the run that has them.
    let back = import(&o.svg).unwrap();
    let mut axes = vec![];
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            axes.extend(t.runs.iter().map(|r| r.style.font_axes.clone()));
        }
    });
    assert_eq!(axes, [Default::default(), set]);
}

/// The bundled Source Sans 3 Regular renamed `family` (13 characters, as long as the original
/// name) with OS/2 `fsType` set to `fs_type`.
fn licensed_font(family: &str, fs_type: u16) -> Vec<u8> {
    let mut data = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").to_vec();
    let table = |data: &[u8], tag: &[u8; 4]| {
        let f = skrifa::FontRef::new(data).unwrap();
        let r = f.table_directory.table_records().iter().find(|r| r.tag().to_be_bytes() == *tag).unwrap();
        (r.offset() as usize, r.length() as usize)
    };
    let (os2, _) = table(&data, b"OS/2");
    data[os2 + 8..os2 + 10].copy_from_slice(&fs_type.to_be_bytes());
    let (name, len) = table(&data, b"name");
    assert_eq!(family.len(), "Source Sans 3".len());
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    for (from, to) in [(utf16("Source Sans 3"), utf16(family)), (b"Source Sans 3".to_vec(), family.as_bytes().to_vec())] {
        let mut i = name;
        while let Some(at) = data[i..name + len].windows(from.len()).position(|w| w == from) {
            data[i + at..i + at + to.len()].copy_from_slice(&to);
            i += at + to.len();
        }
    }
    data
}

#[test]
fn font_licences_are_respected() {
    let db = vectorcraft_text::FontDb::global();
    db.add_font(licensed_font("Sealed Sans 3", 0x0002));
    db.add_font(licensed_font("Wholed Sans 3", 0x0100));
    assert!(db.has_family("Sealed Sans 3") && db.has_family("Wholed Sans 3"));
    let mut d = Document::new(300.0, 200.0);
    add(&mut d, text(Point::new(20.0, 60.0), &[("Restricted ", style("Sealed Sans 3", "Regular")), ("whole", style("Wholed Sans 3", "Regular"))]));
    let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    let fonts = embedded(&o.svg);
    assert_eq!(fonts.len(), 1, "{:?}", o.warnings);
    assert_eq!(fonts[0].0, "\"Wholed Sans 3\"");
    let size = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").len();
    assert!(fonts[0].2.len() + 64 >= size, "embedded whole: {} of {size} bytes", fonts[0].2.len());
    assert!(o.warnings.iter().any(|w| w.contains("Sealed Sans 3") && w.contains("doesn't allow embedding")), "{:?}", o.warnings);
    assert!(o.setting_notes.iter().any(|w| w.contains("Wholed Sans 3") && w.contains("whole")), "{:?}", o.setting_notes);
}

/// The own fill of unpainted type goes on the text when its font is embedded, and stays on the glyph
/// outlines when the font was to be embedded and can't, or draws the type without the kerning or the mark
/// placement that a subset leaves out.
#[test]
fn an_own_fill_stays_on_outlines_without_its_font() {
    for (family, fs_type) in [("Banned Sans 3", 0x0002), ("Allows Sans 3", 0)] {
        vectorcraft_text::FontDb::global().add_font(licensed_font(family, fs_type));
    }
    let checks: [fn(&vectorcraft_text::FontFace) -> bool; _] = [|_| false, |_| true];
    // The font, the type, and whether the type is live where the file may hold no whole font and where it may.
    for (family, chars, live) in [
        ("Banned Sans 3", "HHH", [false, false]),
        ("Allows Sans 3", "HHH", [true, true]),
        ("Allows Sans 3", "AVA", [false, false]),
        ("Allows Sans 3", "x\u{301}", [false, true]),
    ] {
        for (check, live) in checks.into_iter().zip(live) {
            let mut n = text(Point::new(20.0, 60.0), &[(chars, CharStyle { fill: Paint::None, ..style(family, "Regular") })]);
            n.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0).into();
            let mut d = Document::new(300.0, 200.0);
            add(&mut d, n);
            let may_embed_whole = Some(vectorcraft_svg::WholeFontCheck(check));
            let o = export_full(&d, &ExportOptions { embed_fonts: true, may_embed_whole, ..Default::default() }, None);
            assert!(o.svg.contains("<text") && o.svg.contains("#ff0000"), "{family}, {chars}: {}", o.svg);
            assert_eq!(o.svg.contains("<path"), !live, "{family}, {chars}: {:?}: {}", o.warnings, o.svg);
        }
    }
}

/// The bundled Source Sans 3 Regular as the Regular of `family`, with the character `H` only and without
/// capital forms (the `case` feature).
fn font_without_capital_forms(family: &str, postscript: &str) -> Vec<u8> {
    let mut font = vectorcraft_text::test_fonts::limited_font(family, postscript, "H").unwrap();
    while let Some(at) = font.windows(4).position(|w| w == b"case") {
        font[at..at + 4].copy_from_slice(b"zzzz");
    }
    font
}

/// The own fill of unpainted All Caps type goes on the text when a subset of another font draws a character
/// of it. Other type can need that font whole, for an accent on a letter that the font doesn't compose with
/// it. The file holds one copy of the font for all type, with capital forms that the run's own font lacks,
/// and the own fill stays on the glyph outlines.
#[test]
fn an_own_fill_stays_on_outlines_when_other_type_needs_a_font_whole() {
    const FAMILY: &str = "Caseless Sans";
    vectorcraft_text::FontDb::global().add_font(font_without_capital_forms(FAMILY, "CaselessSans-Regular"));
    let allowed: fn(&vectorcraft_text::FontFace) -> bool = |_| true;
    let refused: fn(&vectorcraft_text::FontFace) -> bool = |_| false;
    // Source Sans 3 draws the `Q`, and all of the other type.
    for (other, check, live) in [("e", allowed, true), ("e\u{301}", allowed, true), ("x\u{301}", allowed, false), ("x\u{301}", refused, true)] {
        let st = style(FAMILY, "Regular");
        let mut n = text(Point::new(20.0, 60.0), &[("HQ", CharStyle { fill: Paint::None, all_caps: true, ..st.clone() })]);
        n.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0).into();
        let mut d = Document::new(300.0, 200.0);
        add(&mut d, n);
        add(&mut d, text(Point::new(20.0, 120.0), &[(other, st)]));
        let may_embed_whole = Some(vectorcraft_svg::WholeFontCheck(check));
        let o = export_full(&d, &ExportOptions { embed_fonts: true, may_embed_whole, ..Default::default() }, None);
        assert!(o.svg.contains("<text") && o.svg.contains("#ff0000"), "{other}: {}", o.svg);
        assert_eq!(o.svg.contains("<path"), !live, "{other}: {:?}: {}", o.warnings, o.svg);
    }
}

/// The own fill of unpainted All Caps type stays on the glyph outlines when another font, embedded
/// whole, draws a character of it with capital forms that the run's own font lacks: the file asks for
/// the own font's features only. Such type is outlined on a line with right-to-left type too, and live on
/// a left-to-right line of its own.
#[test]
fn an_own_fill_stays_on_outlines_with_another_fonts_capital_forms() {
    use vectorcraft_text::test_fonts::{PRIVATE_USE_CHAR, RIGHT_TO_LEFT_OPTICAL_FAMILY, limited_font, private_use_font, right_to_left_optical_font};
    let db = vectorcraft_text::FontDb::global();
    db.add_font(right_to_left_optical_font().unwrap());
    let mut whole = private_use_font().unwrap();
    let f = skrifa::FontRef::new(&whole).unwrap();
    let os2 = f.table_directory.table_records().iter().find(|r| r.tag().to_be_bytes() == *b"OS/2").unwrap().offset() as usize;
    // It may be embedded, and not as a subset.
    whole[os2 + 8..os2 + 10].copy_from_slice(&0x0100_u16.to_be_bytes());
    db.add_font(whole);
    db.add_font(limited_font("Casehaving Sans", "CasehavingSans-Regular", "H").unwrap());
    db.add_font(font_without_capital_forms("Caselacking Sans", "CaselackingSans-Regular"));
    for (family, all_caps, live) in [("Caselacking Sans", true, false), ("Caselacking Sans", false, true), ("Casehaving Sans", true, true)] {
        let st = CharStyle { fill: Paint::None, all_caps, ..style(family, "Regular") };
        let mut n = text(Point::new(20.0, 60.0), &[(&format!("H{PRIVATE_USE_CHAR}"), st)]);
        n.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 0, 0)), Paint::None, 0.0).into();
        let mut d = Document::new(300.0, 200.0);
        add(&mut d, n);
        let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
        assert!(o.svg.contains("<text") && o.svg.contains("#ff0000"), "{family}, {all_caps}: {}", o.svg);
        assert_eq!(o.svg.contains("<path"), !live, "{family}, {all_caps}: {:?}", o.warnings);
        for (between, live) in [("", live), ("\n", true)] {
            let capitals = CharStyle { all_caps, ..style(family, "Regular") };
            let hebrew = style(RIGHT_TO_LEFT_OPTICAL_FAMILY, "Regular");
            let chars = format!("H{PRIVATE_USE_CHAR}{between}");
            let mut d = Document::new(300.0, 200.0);
            add(&mut d, text(Point::new(20.0, 60.0), &[(&chars, capitals), ("\u{5D0}\u{5D1}", hebrew)]));
            let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
            let drawn_as = (o.svg.contains("<text"), o.svg.contains("<path"));
            assert_eq!(drawn_as, (live, !live), "{family}, {all_caps}, {between:?}: {:?}: {}", o.warnings, o.svg);
        }
    }
}

/// The family of the fonts only a document carries: no machine has it.
const CARRIED: &str = "Zyxwvu Carried Blocks";

/// A font with a wide low block for `a`, a narrow tall one for `b` and a glyph for `fi`, and the OS/2
/// `fsType` `fs_type`.
fn carried_blocks(fs_type: Option<u16>) -> Vec<u8> {
    use vectorcraft_text::{FileFontInfo, FileGlyph, FileLigature, build_merged_file_font};
    let block = |w: f64, h: f64| shapes::rectangle(Rect::new(0.0, 0.0, w, h)).to_bezpath();
    let info = FileFontInfo { family: CARRIED.into(), style: "Regular".into(), fs_type, ..Default::default() };
    let glyphs =
        [FileGlyph { ch: 'a', outline: block(900.0, 300.0), advance: 1000.0 }, FileGlyph { ch: 'b', outline: block(200.0, 800.0), advance: 300.0 }];
    let ligature = FileLigature { text: "fi".into(), outline: block(700.0, 700.0), advance: 800.0 };
    build_merged_file_font(&info, &[], &glyphs, &[ligature]).unwrap()
}

/// Type `runs` in a document that carries `font` for the family [`CARRIED`], `edit`ed before the
/// font is bound.
fn carried_doc(font: Vec<u8>, runs: &[(&str, CharStyle)], edit: impl FnOnce(&mut TextObject)) -> Document {
    use vectorcraft_doc::{FILE_FONT_MIME, FileFont, FileFonts, ImageBlob};
    let mut d = Document::new(300.0, 200.0);
    d.images.insert("carried".into(), ImageBlob::new(FILE_FONT_MIME, font));
    let mut n = text(Point::new(20.0, 60.0), runs);
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    let fonts = vec![FileFont { family: CARRIED.into(), style: "Regular".into(), key: "carried".into() }];
    t.file_fonts = Some(Box::new(FileFonts::new(fonts, &t.plain_text())));
    edit(t);
    add(&mut d, n);
    assert!(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut d).is_empty());
    d
}

/// The warnings that say type in a carried font is written as outlines.
fn carried_warnings(o: &vectorcraft_svg::Output) -> Vec<&str> {
    o.warnings.iter().map(String::as_str).filter(|w| w.contains("only the document carries")).collect()
}

/// Viewers can't find a font only the document carries by its name: its type, also beside type in
/// an installed font and on a path, is written as the outlines the canvas draws, with one warning
/// (#13926).
#[test]
fn type_in_a_carried_font_is_outlined_as_the_canvas_draws_it() {
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    let carried = style(CARRIED, "Regular");
    let line = shapes::line(Point::new(0.0, 0.0), Point::new(200.0, 40.0));
    let on_path = |t: &mut TextObject| t.kind = vectorcraft_doc::TextKind::OnPath { path: line, start: 0.0, end: None };
    let docs = [
        carried_doc(carried_blocks(None), &[("abab", carried.clone())], |_| {}),
        carried_doc(carried_blocks(None), &[("ab", carried.clone()), (" Hello", style("Source Sans 3", "Regular"))], |_| {}),
        carried_doc(carried_blocks(None), &[("abab", carried)], on_path),
    ];
    for mut d in docs {
        // A second object in the same font adds no second warning.
        let again = Node::clone(&d.layers[0].editing_children()[0]);
        add(&mut d, again);
        let o = export_full(&d, &ExportOptions::default(), None);
        assert!(!o.svg.contains("<text") && !o.svg.contains(CARRIED), "{}", o.svg);
        assert_eq!(carried_warnings(&o).len(), 1, "{:?}", o.warnings);
        assert_similar(&render_artboard(&d), &render_artboard(&import(&o.svg).unwrap()), 40.0, 0.01);
    }
}

/// With its font embedded, type in a carried font stays text; where the font can't be embedded with
/// every glyph the type uses, it is outlined and the warning says why.
#[test]
fn embedding_a_carried_font_keeps_its_type_live_where_the_font_can_be_embedded() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_font};
    let carried = |s: &str, font: Vec<u8>| carried_doc(font, &[(s, style(CARRIED, "Regular"))], |_| {});
    let embed = ExportOptions { embed_fonts: true, ..Default::default() };
    let o = export_full(&carried("abab", carried_blocks(None)), &embed, None);
    let fonts = embedded(&o.svg);
    assert!(o.svg.contains("<text"), "{}", o.svg);
    assert_eq!(fonts.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), [format!("\"{CARRIED}\"")], "{}", o.svg);
    let font = skrifa::FontRef::new(&fonts[0].2).unwrap();
    assert!(['a', 'b'].iter().all(|c| font.cmap().unwrap().map_codepoint(*c).is_some()));
    assert!(o.warnings.is_empty(), "{:?}", o.warnings);

    let tiny = ExportOptions { profile: Profile::Tiny12, ..embed.clone() };
    let bitmap = colour_bitmap_font(false).unwrap();
    let color = COLOUR_CHAR.to_string();
    for (s, font, options, why) in [
        ("abab", carried_blocks(None), &tiny, "Tiny"),
        ("abab", carried_blocks(Some(0x0002)), &embed, "license"),
        // May be embedded whole only, and the document has just the glyphs its file shows.
        ("abab", carried_blocks(Some(0x0100)), &embed, "license"),
        ("abfi", carried_blocks(None), &embed, "ligatures"),
        (color.as_str(), bitmap, &embed, "color glyphs"),
    ] {
        let o = export_full(&carried(s, font), options, None);
        assert!(!o.svg.contains("<text") && !o.svg.contains("@font-face"), "{why}: {}", o.svg);
        let warnings = carried_warnings(&o);
        assert!(warnings.len() == 1 && warnings[0].contains(why), "{why}: {:?}", o.warnings);
        // A warning about a license names the font it is about.
        assert_eq!(warnings[0].contains(&format!("{CARRIED} Regular")), why == "license", "{:?}", o.warnings);
    }
}

/// Two fonts of one family and style that a document carries for different type are each embedded
/// under a family name of their own.
#[test]
fn two_carried_fonts_of_one_name_are_told_apart() {
    use vectorcraft_doc::{FILE_FONT_MIME, FileFont, FileFonts, ImageBlob};
    let mut d = carried_doc(carried_blocks(None), &[("abab", style(CARRIED, "Regular"))], |_| {});
    // Its embedding permissions make it another font: the same bytes are one font.
    d.images.insert("second".into(), ImageBlob::new(FILE_FONT_MIME, carried_blocks(Some(0x0008))));
    let mut n = text(Point::new(20.0, 120.0), &[("baba", style(CARRIED, "Regular"))]);
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    let fonts = vec![FileFont { family: CARRIED.into(), style: "Regular".into(), key: "second".into() }];
    t.file_fonts = Some(Box::new(FileFonts::new(fonts, "baba")));
    add(&mut d, n);
    assert!(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut d).is_empty());
    let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    let mut families: Vec<String> = embedded(&o.svg).into_iter().map(|f| f.0).collect();
    families.sort();
    assert_eq!(families, [format!("\"{CARRIED} Regular\""), format!("\"{CARRIED}\"")], "{}", o.svg);
}

/// The font of Thai marks, or of an accent on a letter that it doesn't compose with, is embedded whole,
/// with the layout features that place them, and a note says why. Where its whole file is refused, it is
/// embedded as a subset, with a warning. Type without such marks takes a subset either way.
#[test]
fn a_font_that_places_marks_is_embedded_whole() {
    use vectorcraft_text::test_fonts::{THAI_MARK_FAMILY, thai_mark_font};
    const ACCENTS: &str = "Accent Sans 3";
    vectorcraft_text::FontDb::global().add_font(thai_mark_font().unwrap());
    vectorcraft_text::FontDb::global().add_font(licensed_font(ACCENTS, 0));
    let checks: [fn(&vectorcraft_text::FontFace) -> bool; _] = [|_| true, |_| false];
    for (family, chars, marks) in
        [(THAI_MARK_FAMILY, "ก\u{0E49}", true), (THAI_MARK_FAMILY, "กก", false), (ACCENTS, "x\u{301}", true), (ACCENTS, "e\u{301}", false)]
    {
        for (check, allowed) in checks.into_iter().zip([true, false]) {
            let mut d = Document::new(300.0, 200.0);
            add(&mut d, text(Point::new(20.0, 60.0), &[(chars, style(family, "Regular"))]));
            let may_embed_whole = Some(vectorcraft_svg::WholeFontCheck(check));
            let o = export_full(&d, &ExportOptions { embed_fonts: true, may_embed_whole, ..Default::default() }, None);
            let fonts = embedded(&o.svg);
            // The mark is written together with its letter, for the reader to place.
            assert!(o.svg.contains(&format!(">{chars}<")) && fonts.len() == 1, "{chars}, {allowed}: {:?}: {}", o.warnings, o.svg);
            let font = skrifa::FontRef::new(&fonts[0].2).unwrap();
            let mapped = chars.chars().filter(|c| font.cmap().unwrap().map_codepoint(*c).is_some()).count();
            assert_eq!(mapped, 2, "{chars}, {allowed}");
            assert_eq!(font.gpos().is_ok(), marks && allowed, "{chars}, {allowed}");
            let says = |notes: &[String]| notes.iter().filter(|w| w.contains(family) && w.contains("its marks")).count();
            let counts = (says(&o.setting_notes), says(&o.warnings));
            assert_eq!(counts, (usize::from(marks && allowed), usize::from(marks && !allowed)), "{chars}, {allowed}: {:?}", o.warnings);
        }
    }
}

/// An old Korean syllable in jamo keeps the font's layout features. A modern syllable takes a subset.
#[test]
fn a_font_that_shapes_old_korean_jamo_is_embedded_whole() {
    use vectorcraft_text::test_fonts::one_glyph_font;
    const FAMILY: &str = "Old Korean Jamo Test";
    let font = one_glyph_font(FAMILY, "OldKoreanJamoTest-Regular", "\u{1112}\u{1161}\u{119E}\u{D558}").unwrap();
    vectorcraft_text::FontDb::global().add_font(font);
    for (chars, count, whole) in [("\u{1112}\u{119E}", 2, true), ("\u{1112}\u{1161}", 2, false), ("\u{D558}", 1, false)] {
        let mut d = Document::new(300.0, 200.0);
        add(&mut d, text(Point::new(20.0, 60.0), &[(chars, style(FAMILY, "Regular"))]));
        let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
        let fonts = embedded(&o.svg);
        assert!(o.svg.contains(&format!(">{chars}<")) && fonts.len() == 1, "{chars}: {:?}: {}", o.warnings, o.svg);
        let font = skrifa::FontRef::new(&fonts[0].2).unwrap();
        let mapped = chars.chars().filter(|c| font.cmap().unwrap().map_codepoint(*c).is_some()).count();
        assert_eq!(mapped, count, "{chars}");
        assert_eq!(font.gsub().is_ok(), whole, "{chars}");
    }
}

/// Type with marks on a line with right-to-left type is live text in a font that is embedded whole for
/// them. It is written as outlines where the whole font is refused, and in a style of a variable font
/// whose embedded copy can place the marks elsewhere.
#[test]
fn marks_beside_right_to_left_type_are_live_in_a_font_embedded_whole() {
    use vectorcraft_text::test_fonts::{
        RIGHT_TO_LEFT_OPTICAL_FAMILY, THAI_MARK_FAMILY, THAI_VARIABLE_FAMILY, right_to_left_optical_font, thai_mark_font, thai_variable_font,
    };
    const ACCENTS: &str = "Beside Sans 3";
    let db = vectorcraft_text::FontDb::global();
    for font in [thai_mark_font(), thai_variable_font(true), right_to_left_optical_font(), Some(licensed_font(ACCENTS, 0))] {
        db.add_font(font.unwrap());
    }
    let allowed: fn(&vectorcraft_text::FontFace) -> bool = |_| true;
    let refused: fn(&vectorcraft_text::FontFace) -> bool = |_| false;
    for (family, font_style, chars, check, live) in [
        (THAI_MARK_FAMILY, "Regular", "ก\u{0E49} ", allowed, true),
        (THAI_MARK_FAMILY, "Regular", "ก\u{0E49} ", refused, false),
        (THAI_VARIABLE_FAMILY, "Regular", "ก\u{0E49} ", allowed, true),
        (THAI_VARIABLE_FAMILY, "Bold", "ก\u{0E49} ", allowed, false),
        (ACCENTS, "Regular", "x\u{301} ", allowed, true),
        (ACCENTS, "Regular", "x\u{301} ", refused, false),
    ] {
        let hebrew = style(RIGHT_TO_LEFT_OPTICAL_FAMILY, "Regular");
        let mut d = Document::new(300.0, 200.0);
        add(&mut d, text(Point::new(20.0, 60.0), &[(chars, style(family, font_style)), ("\u{5D0}\u{5D1}", hebrew)]));
        let may_embed_whole = Some(vectorcraft_svg::WholeFontCheck(check));
        let o = export_full(&d, &ExportOptions { embed_fonts: true, may_embed_whole, ..Default::default() }, None);
        assert_eq!((o.svg.contains("<text"), o.svg.contains("<path")), (live, !live), "{family} {font_style}: {:?}: {}", o.warnings, o.svg);
        let whole = embedded(&o.svg).iter().filter(|f| skrifa::FontRef::new(&f.2).unwrap().gpos().is_ok()).count();
        assert_eq!(whole, usize::from(live), "{family} {font_style}: {:?}", o.setting_notes);
    }
}

/// A style of a variable font whose mark positions change along its axis is embedded with those of the
/// default style, and a warning says so. The default style and type without marks have no warning.
#[test]
fn thai_marks_of_a_variable_style_are_embedded_with_a_warning() {
    use vectorcraft_text::test_fonts::{THAI_VARIABLE_FAMILY, thai_variable_font};
    vectorcraft_text::FontDb::global().add_font(thai_variable_font(true).unwrap());
    for (chars, font_style, warned) in [("ก\u{0E49}", "Bold", true), ("ก\u{0E49}", "Regular", false), ("กก", "Bold", false)] {
        let mut d = Document::new(300.0, 200.0);
        add(&mut d, text(Point::new(20.0, 60.0), &[(chars, style(THAI_VARIABLE_FAMILY, font_style))]));
        let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
        assert_eq!(embedded(&o.svg).len(), 1, "{chars}, {font_style}: {}", o.svg);
        let says = o.warnings.iter().filter(|w| w.contains(THAI_VARIABLE_FAMILY) && w.contains("its marks")).count();
        assert_eq!(says, usize::from(warned), "{chars}, {font_style}: {:?}", o.warnings);
    }
}

/// The font of a Devanagari conjunct is embedded whole, with the features that form it, or as a subset
/// with a warning where its whole file is refused. In a Standard composer, which sets the characters one
/// by one, and without a sign that joins or marks them, the type takes a subset. A paragraph that
/// needs the whole font is enough, and each paragraph counts with its own composer.
#[test]
fn a_font_that_forms_conjuncts_is_embedded_whole_for_shaped_type() {
    use vectorcraft_doc::Composer::{EveryLine, StandardEveryLine};
    use vectorcraft_text::test_fonts::{CONJUNCT_FAMILY, conjunct_font};
    vectorcraft_text::FontDb::global().add_font(conjunct_font().unwrap());
    let checks: [fn(&vectorcraft_text::FontFace) -> bool; _] = [|_| true, |_| false];
    // The type and the composer of each of its paragraphs.
    for (chars, composers, shaped) in [
        ("क\u{94D}क\u{93F}", &[EveryLine][..], true),
        ("क\u{94D}क\u{93F}", &[StandardEveryLine], false),
        ("कक", &[EveryLine], false),
        ("क\u{94D}क\u{93F}\nक\u{94D}क\u{93F}", &[StandardEveryLine, EveryLine], true),
        ("क\u{94D}क\u{93F}\nकक", &[StandardEveryLine, EveryLine], false),
        ("कक\nक\u{94D}क\u{93F}", &[EveryLine, StandardEveryLine], false),
    ] {
        for (check, allowed) in checks.into_iter().zip([true, false]) {
            let mut d = Document::new(300.0, 200.0);
            let mut n = text(Point::new(20.0, 60.0), &[(chars, style(CONJUNCT_FAMILY, "Regular"))]);
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            for (i, composer) in composers.iter().enumerate() {
                t.edit_paras(Some(i..i + 1), |p| p.composer = *composer);
            }
            add(&mut d, n);
            let may_embed_whole = Some(vectorcraft_svg::WholeFontCheck(check));
            let o = export_full(&d, &ExportOptions { embed_fonts: true, may_embed_whole, ..Default::default() }, None);
            let case = format!("{chars}, {composers:?}, {allowed}");
            let fonts = embedded(&o.svg);
            assert!(o.svg.contains("<text") && fonts.len() == 1, "{case}: {:?}: {}", o.warnings, o.svg);
            let font = skrifa::FontRef::new(&fonts[0].2).unwrap();
            let unmapped: Vec<char> = chars.chars().filter(|c| *c != '\n' && font.cmap().unwrap().map_codepoint(*c).is_none()).collect();
            assert!(unmapped.is_empty(), "{case}: {unmapped:?}");
            assert_eq!(font.gsub().is_ok(), shaped && allowed, "{case}");
            let says = |notes: &[String]| notes.iter().filter(|w| w.contains(CONJUNCT_FAMILY) && w.contains("its marks")).count();
            let counts = (says(&o.setting_notes), says(&o.warnings));
            assert_eq!(counts, (usize::from(shaped && allowed), usize::from(shaped && !allowed)), "{case}: {:?}", o.warnings);
            // The whole font shapes the paragraph of the Standard composer as well.
            let standard = o.warnings.iter().filter(|w| w.contains(CONJUNCT_FAMILY) && w.contains("Standard composer")).count();
            assert_eq!(standard, usize::from(shaped && allowed && composers.contains(&StandardEveryLine)), "{case}: {:?}", o.warnings);
        }
    }
}

/// A license that forbids subsetting keeps the conjunct features even for Standard composer text.
/// The warning applies only to the paragraph that leaves the conjunct unshaped.
#[test]
fn a_whole_only_conjunct_font_warns_only_for_standard_composer_text() {
    use vectorcraft_doc::Composer::{EveryLine, StandardEveryLine};
    use vectorcraft_text::test_fonts::{conjunct_font, name_table, with_fs_type, with_tables};

    const FAMILY: &str = "Whole Conjunct Test Sans";
    const TEXT: &str = "क\u{94d}क\u{93f}";
    let names = name_table(&[(1, FAMILY), (2, "Regular"), (4, "Whole Conjunct Test Sans Regular"), (6, "WholeConjunctTestSans-Regular")]).unwrap();
    let licensed = with_fs_type(conjunct_font().unwrap(), 0x0100).unwrap();
    let source = with_tables(&licensed, &[(b"name", Some(names))]).unwrap();
    let font = skrifa::FontRef::new(&source).unwrap();
    let glyph_count = font.maxp().unwrap().num_glyphs();
    let gsub = skrifa::Tag::new(b"GSUB");
    let source_gsub = font.table_data(gsub).unwrap().as_bytes().to_vec();
    assert_eq!(vectorcraft_text::FontDb::global().add_font(source), 1);

    for (composer, expected_warnings) in [(StandardEveryLine, 1), (EveryLine, 0)] {
        let mut d = Document::new(300.0, 200.0);
        let mut n = text(Point::new(20.0, 60.0), &[(TEXT, style(FAMILY, "Regular"))]);
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.edit_paras(Some(0..1), |p| p.composer = composer);
        add(&mut d, n);
        let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
        assert!(o.svg.contains("<text"), "{composer:?}: {}", o.svg);
        let fonts = embedded(&o.svg);
        assert_eq!(fonts.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["\"Whole Conjunct Test Sans\""], "{composer:?}: {:?}", o.warnings);
        let embedded = skrifa::FontRef::new(&fonts[0].2).unwrap();
        assert_eq!(embedded.maxp().unwrap().num_glyphs(), glyph_count, "{composer:?}");
        assert_eq!(embedded.table_data(gsub).unwrap().as_bytes(), source_gsub.as_slice(), "{composer:?} keeps the conjunct features");
        let whole_notes = o.setting_notes.iter().filter(|n| n.contains(FAMILY) && n.contains("its license doesn't allow subsetting")).count();
        assert_eq!(whole_notes, 1, "{composer:?}: {:?}", o.setting_notes);
        let warnings = o.warnings.iter().filter(|w| w.contains(FAMILY) && w.contains("Standard composer")).count();
        assert_eq!(warnings, expected_warnings, "{composer:?}: {:?}", o.warnings);
    }
}

/// An installed font that can only be embedded whole and is refused is left out of the SVG:
/// bidirectional type is outlined for it. Left-to-right type stays live, and so does all of it with
/// the font allowed. Type in a carried font with that license is outlined either way.
#[test]
fn type_that_needs_a_font_left_out_of_the_file_is_outlined() {
    let folder = "Refusd Sans 3";
    vectorcraft_text::FontDb::global().add_font(licensed_font(folder, 0x0100));
    assert!(vectorcraft_text::FontDb::global().has_family(folder));
    let rtl = |st: CharStyle| CharStyle { char_direction: Some(vectorcraft_doc::ParaDirection::RightToLeft), ..st };
    let carried = |st: CharStyle| carried_doc(carried_blocks(Some(0x0100)), &[("abab", st)], |_| {});
    let installed = |st: CharStyle| {
        let mut d = Document::new(300.0, 200.0);
        add(&mut d, text(Point::new(20.0, 60.0), &[("abab", st)]));
        d
    };
    let checks: [fn(&vectorcraft_text::FontFace) -> bool; _] = [|_| true, |_| false];
    for d in [carried(style(CARRIED, "Regular")), carried(rtl(style(CARRIED, "Regular")))] {
        for check in checks {
            let may_embed_whole = Some(vectorcraft_svg::WholeFontCheck(check));
            let o = export_full(&d, &ExportOptions { embed_fonts: true, may_embed_whole, ..Default::default() }, None);
            assert!(!o.svg.contains("<text") && embedded(&o.svg).is_empty(), "{:?}: {}", o.warnings, o.svg);
            let warnings = carried_warnings(&o);
            assert!(warnings.len() == 1 && warnings[0].contains("license doesn't allow embedding"), "{:?}", o.warnings);
        }
    }
    for (name, d, why) in [
        ("installed, right to left", installed(rtl(style(folder, "Regular"))), Some("bidirectional text")),
        ("installed", installed(style(folder, "Regular")), None),
    ] {
        let export = |check: fn(&vectorcraft_text::FontFace) -> bool| {
            let may_embed_whole = Some(vectorcraft_svg::WholeFontCheck(check));
            export_full(&d, &ExportOptions { embed_fonts: true, may_embed_whole, ..Default::default() }, None)
        };
        let allowed = export(|_| true);
        assert!(allowed.svg.contains("<text") && embedded(&allowed.svg).len() == 1, "{name}: {:?}: {}", allowed.warnings, allowed.svg);
        let refused = export(|_| false);
        assert!(embedded(&refused.svg).is_empty(), "{name}: {}", refused.svg);
        assert_eq!(refused.svg.contains("<text"), why.is_none(), "{name}: {:?}: {}", refused.warnings, refused.svg);
        let scope = |w: &&String| w.contains("can only be embedded whole, and its file is outside the allowed read scope");
        let warnings: Vec<_> = refused.warnings.iter().filter(scope).collect();
        assert!(warnings.len() == 1 && why.is_none_or(|why| warnings[0].starts_with(why)), "{name}: {:?}", refused.warnings);
    }
    // A font the license keeps out of the file has the same effect on bidirectional type, and one that
    // may be subset needs no whole file.
    for (family, fs_type, live) in [("Forbid Sans 3", 0x0002, false), ("Subset Sans 3", 0, true)] {
        vectorcraft_text::FontDb::global().add_font(licensed_font(family, fs_type));
        let may_embed_whole = Some(vectorcraft_svg::WholeFontCheck(|_| false));
        let o =
            export_full(&installed(rtl(style(family, "Regular"))), &ExportOptions { embed_fonts: true, may_embed_whole, ..Default::default() }, None);
        assert!(o.svg.contains("<text") == live && embedded(&o.svg).len() == usize::from(live), "{family}: {:?}: {}", o.warnings, o.svg);
        assert_ne!(live, o.warnings.iter().any(|w| w.contains("license doesn't allow embedding")), "{family}: {:?}", o.warnings);
    }
}

/// Edited type no longer takes the carried font, and type that Outline Text or another reason
/// already writes as outlines says nothing of the font.
#[test]
fn only_live_type_drawn_in_a_carried_font_is_outlined_for_it() {
    let carried = style(CARRIED, "Regular");
    let edited = carried_doc(carried_blocks(None), &[("abab", carried.clone())], |t| t.runs[0].text.push('a'));
    let o = export_full(&edited, &ExportOptions::default(), None);
    assert!(o.svg.contains("<text") && carried_warnings(&o).is_empty(), "{:?}: {}", o.warnings, o.svg);
    // Installed type beside the kept font's reference is live too.
    let installed = carried_doc(carried_blocks(None), &[("abab", style("Source Sans 3", "Regular"))], |_| {});
    let o = export_full(&installed, &ExportOptions::default(), None);
    assert!(o.svg.contains("<text") && carried_warnings(&o).is_empty(), "{:?}: {}", o.warnings, o.svg);

    let plain = carried_doc(carried_blocks(None), &[("abab", carried.clone())], |_| {});
    let vertical = carried_doc(carried_blocks(None), &[("abab", carried.clone())], |t| t.vertical = true);
    let mut rtl = carried.clone();
    rtl.char_direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
    let line = shapes::line(Point::new(0.0, 0.0), Point::new(200.0, 40.0));
    let rtl = carried_doc(carried_blocks(None), &[("abab", rtl)], |t| {
        t.kind = vectorcraft_doc::TextKind::OnPath { path: line.clone(), start: 0.0, end: None };
    });
    let bracketed = carried_doc(carried_blocks(None), &[("abab", carried)], |t| {
        t.kind = vectorcraft_doc::TextKind::OnPath { path: line, start: 0.0, end: Some(0.9) };
    });
    for (d, outline_text, why) in
        [(plain, true, None), (vertical, false, None), (rtl, false, Some("bidirectional")), (bracketed, false, Some("end bracket"))]
    {
        let o = export_full(&d, &ExportOptions { outline_text, ..Default::default() }, None);
        assert!(!o.svg.contains("<text") && carried_warnings(&o).is_empty(), "{:?}: {}", o.warnings, o.svg);
        assert!(why.is_none_or(|why| o.warnings.iter().any(|w| w.contains(why))), "{why:?}: {:?}", o.warnings);
    }
}

proptest::proptest! {
    /// Reading any bytes as SVG text never panics: byte order marks with odd or unpaired UTF-16,
    /// declarations naming encodings, junk.
    // test-lint: allow no-assertion a fuzz test: any bytes may decode or not; they only must not panic
    #[test]
    fn any_bytes_decode_or_fail_cleanly(
        head in proptest::sample::select(vec![&b""[..], &[0xfe, 0xff][..], &[0xff, 0xfe][..], &[0xef, 0xbb, 0xbf][..], &b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>"[..], &b"<?xml encoding='latin1"[..]]),
        body in proptest::collection::vec(proptest::num::u8::ANY, 0..64),
    ) {
        let bytes: Vec<u8> = head.iter().chain(&body).copied().collect();
        let _ = text_of(&bytes);
        let _ = text_of(&compress_bytes(&bytes));
    }
}
