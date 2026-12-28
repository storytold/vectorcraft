//! Spot inks whose names are longer than a PostScript name (127 bytes) or a line of the header
//! comments (255 characters) holds.

use super::*;

/// The warnings of `out` for shortened ink names.
fn shortened(out: &EpsOutput) -> Vec<&String> {
    out.warnings.iter().filter(|w| w.contains("127 bytes")).collect()
}

#[test]
fn long_ink_names_are_shortened_alike_in_every_color_space_and_the_header() {
    let stem = "v".repeat(127);
    let long = [format!("{stem}A"), format!("{stem}B")];
    let mut d = spot_gradient_doc(vec![spot_stop(0.0, &long[0], GOLD, 1.0), spot_stop(1.0, &long[1], LEAF, 1.0)]);
    d.swatches.extend([spot_swatch(&long[0], GOLD), spot_swatch(&long[1], LEAF)]);
    let out = export(&d, &opts(&d), None, None).unwrap();
    let ps = text(&out);
    let numbered = format!("{} 2", "v".repeat(115));
    assert!(ps.contains(&format!("/VCsp0 [/Separation ({stem}) cvn /DeviceCMYK {{")), "{ps}");
    assert!(ps.contains(&format!("/VCsp1 [/Separation ({numbered}) cvn /DeviceCMYK {{")), "{ps}");
    let one_line = ps.replace('\n', " ");
    assert!(one_line.contains(&format!("/VCdn0 [/DeviceN [({stem}) cvn ({numbered}) cvn ] /DeviceCMYK")), "{ps}");
    assert!(ps.contains(&format!("%%DocumentCustomColors: ({stem})\n%%+ ({numbered})\n%%CMYKCustomColor: 0 0.2 0.8 0.1 ({stem})\n")), "{ps}");
    checked_page(&ps);
    let warnings = shortened(&out);
    assert_eq!(warnings.len(), 2, "one warning an ink: {warnings:?}");
    assert!(warnings[0].contains(&format!("`{stem}`")) && warnings[1].contains(&format!("`{numbered}`")), "{warnings:?}");
}

/// The 127th byte of the name is inside a character, which is left out whole.
#[test]
fn a_long_ink_name_is_cut_between_two_characters() {
    let start = "v".repeat(126);
    let d = spot_and_plain_doc(&format!("{start}é"), GOLD, 1.0);
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert!(ps.contains(&format!("[/Separation ({start}) cvn ")), "{ps}");
}

/// Accented letters take eight characters each of a line, and four values of six characters are the
/// most an ink's color takes: the names are shortened to the line though they are within 127 bytes.
#[test]
fn header_lines_with_long_escaped_names_and_titles_hold_255_characters() {
    let accents = "é".repeat(30);
    let long = [format!("{accents}A"), format!("{accents}B")];
    let ink = Color::cmyk(0.1234, 0.2345, 0.3456, 0.4567);
    let mut d = spot_gradient_doc(vec![spot_stop(0.0, &long[0], ink, 1.0), spot_stop(1.0, &long[1], ink, 1.0)]);
    d.swatches.extend(long.each_ref().map(|name| spot_swatch(name, ink)));
    let options = opts(&d);
    let (editing, _) = eps_editing_data(&d, &AiEditingOptions::default(), options.region).unwrap();
    let out = export(&d, &EpsOptions { title: "é".repeat(200), editing: Some(editing), ..options }, None, None).unwrap();
    let ps = text(&out);
    let (header, _) = ps.split_once("%%EndComments\n").unwrap();
    let past: Vec<&str> = header.lines().filter(|l| l.len() > 255 || !l.is_ascii()).collect();
    assert!(past.is_empty(), "{past:?}");
    let e = r"\303\251";
    assert!(header.contains(&format!("%%Title: ({})\n", e.repeat(30))), "{header}");
    let written = [e.repeat(25), format!("{} 2", e.repeat(24))];
    let colors = format!("%%CMYKCustomColor: 0.1234 0.2345 0.3456 0.4567 ({})\n%%+ 0.1234 0.2345 0.3456 0.4567 ({})\n", written[0], written[1]);
    assert!(header.contains(&colors), "{header}");
    let space = format!("[/DeviceN [({}) cvn ({}) cvn ]", written[0], written[1]);
    assert!(ps.replace('\n', " ").contains(&space), "the program names the header's inks: {ps}");
    let warnings: Vec<_> = out.warnings.iter().filter(|w| w.contains("a line of PostScript's header comments")).collect();
    assert_eq!(warnings.len(), 2, "one warning an ink: {:?}", out.warnings);
    // The editing data has the full names.
    let read = import_trusting(&out.bytes, true, true).unwrap();
    assert_eq!(spot_inks(&read.document), ["Gold Ink", "Leaf Ink", long[0].as_str(), long[1].as_str()], "{:?}", read.warnings);
}

/// The lines of `ps` with more than 255 characters, cut to their starts.
fn past_255(ps: &str) -> Vec<&str> {
    ps.lines().filter(|l| l.len() > 255).map(|l| l.get(..60).unwrap_or(l)).collect()
}

/// A DeviceN space names all its inks: 32 names of 127 bytes take over 4,000 characters.
#[test]
fn a_color_space_of_32_long_named_inks_is_in_lines_of_255_characters() {
    let names: Vec<String> = (0..32).map(|i| format!("{i:02}{}", "v".repeat(125))).collect();
    let stops = names.iter().enumerate().map(|(i, n)| spot_stop(i as f32 / 31.0, n, GOLD, 1.0)).collect();
    let mut d = spot_gradient_doc(stops);
    d.swatches.extend(names.iter().map(|n| spot_swatch(n, GOLD)));
    let ps = text(&export(&d, &opts(&d), None, None).unwrap());
    assert_eq!(past_255(&ps), Vec::<&str>::new());
    let inks: String = names.iter().map(|n| format!("({n}) cvn ")).collect();
    assert!(ps.replace('\n', " ").contains(&format!("/VCdn0 [/DeviceN [{inks}] /DeviceCMYK {{32 array astore 0")), "{ps}");
    checked_page(&ps);
}

/// The definition of an ink whose name takes 200 characters goes on in a second line, and the page
/// that uses it reads back in that ink.
#[test]
fn a_page_with_a_color_space_on_two_lines_reads_back_in_its_ink() {
    let name = "é".repeat(25);
    let d = spot_and_plain_doc(&name, GOLD, 1.0);
    let options = opts(&d);
    let (editing, _) = eps_editing_data(&d, &AiEditingOptions::default(), options.region).unwrap();
    let out = export(&d, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    let ps = text(&out);
    let (program, _) = ps.split_once("%%EOF\n").unwrap();
    assert_eq!(past_255(program), Vec::<&str>::new());
    let space = format!("/VCsp0 [/Separation ({}) cvn /DeviceCMYK {{", r"\303\251".repeat(25));
    assert!(program.replace('\n', " ").contains(&space), "{program}");
    // The first two are the page's `%%BoundingBox` and `%%HiResBoundingBox`.
    let resized = ps.replacen("BoundingBox: 0 0 200 200\n", "BoundingBox: 0 0 300 250\n", 2);
    let read = import_trusting(resized.as_bytes(), true, true).unwrap();
    assert!(read.warnings.iter().any(|w| w.starts_with("the file's layers weren't read")), "{:?}", read.warnings);
    assert_eq!(linked_fills(&read.document), [(name, 1.0)], "{:?}", read.warnings);
}

#[test]
fn an_ink_name_of_127_bytes_is_written_whole() {
    let name = "v".repeat(127);
    let d = spot_and_plain_doc(&name, GOLD, 1.0);
    let out = export(&d, &opts(&d), None, None).unwrap();
    assert!(text(&out).contains(&format!("[/Separation ({name}) cvn ")), "{}", text(&out));
    assert!(shortened(&out).is_empty(), "{:?}", out.warnings);
}

#[test]
fn editable_eps_keeps_the_full_ink_name_and_any_other_program_ink() {
    let name = "v".repeat(128);
    let other = "w".repeat(127);
    let d = spot_and_plain_doc(&name, GOLD, 1.0);
    let options = opts(&d);
    let (editing, _) = eps_editing_data(&d, &AiEditingOptions::default(), options.region).unwrap();
    let out = export(&d, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    assert!(native(&out.bytes).is_none());

    let with_other = text(&out).replacen("%%EndComments\n", &format!("%%CMYKCustomColor: 1 0 1 0 ({other})\n%%EndComments\n"), 1);
    for (bytes, expected) in [(out.bytes.as_slice(), vec![name.as_str()]), (with_other.as_bytes(), vec![name.as_str(), other.as_str()])] {
        let read = import_trusting(bytes, true, true).unwrap();
        assert_eq!(spot_inks(&read.document), expected, "{:?}", read.warnings);
        assert_eq!(linked_fills(&read.document), [(name.clone(), 1.0)], "{:?}", read.warnings);
    }
}

/// The names of the spot swatches of `d`, sorted.
fn spot_inks(d: &Document) -> Vec<&str> {
    let mut inks: Vec<_> = d.swatches_iter().filter(|s| s.spot).map(|s| s.name.as_str()).collect();
    inks.sort_unstable();
    inks
}

/// The swatch and tint of each solid fill of `d` that links to one.
fn linked_fills(d: &Document) -> Vec<(String, f32)> {
    let link = |p: Paint| if let Paint::Solid { swatch: Some(name), tint, .. } = p { Some((name, tint)) } else { None };
    fill_paints(d).into_iter().filter_map(link).collect()
}

/// An EPS whose editing data is for a page of another size comes in as its page, whose art is in the
/// one ink the palette of the editing data has.
#[test]
fn an_editable_eps_that_comes_in_as_its_page_has_a_long_named_ink_once() {
    let name = "v".repeat(128);
    let d = spot_and_plain_doc(&name, GOLD, 1.0);
    let options = opts(&d);
    let (editing, _) = eps_editing_data(&d, &AiEditingOptions::default(), options.region).unwrap();
    let out = export(&d, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    // The first two are the page's `%%BoundingBox` and `%%HiResBoundingBox`.
    let resized = text(&out).replacen("BoundingBox: 0 0 200 200\n", "BoundingBox: 0 0 300 250\n", 2);
    let read = import_trusting(resized.as_bytes(), true, true).unwrap();
    assert!(read.warnings.iter().any(|w| w.starts_with("the file's layers weren't read")), "{:?}", read.warnings);
    assert_eq!(spot_inks(&read.document), [name.as_str()], "{:?}", read.warnings);
    assert_eq!(linked_fills(&read.document), [(name, 1.0)], "{:?}", read.warnings);
}

/// A spot swatch that is a tint of another one is an ink of the page too. When its name is the cut
/// name of a long one, or is a long one itself, both inks of a page that comes in in place of its
/// layers keep their names and stay spot inks.
#[test]
fn a_tint_swatch_and_a_long_named_ink_keep_their_names_and_plates() {
    let cut = "v".repeat(127);
    for tint in [cut.clone(), format!("{cut}B")] {
        a_tint_swatch_and_a_long_named_ink_come_back(&tint, &format!("{cut}A"));
    }
}

/// The page's ink of a default swatch's name is in that swatch's color group, and keeps its plate too.
#[test]
fn a_tint_swatch_named_like_a_default_swatch_in_a_group_keeps_its_plate() {
    a_tint_swatch_and_a_long_named_ink_come_back("Bright Red", "Leaf Ink");
}

/// `tint` is the name of the spot swatch that tints another one.
fn a_tint_swatch_and_a_long_named_ink_come_back(tint: &str, long: &str) {
    let read = page_with_a_tint_swatch(tint, long, 0);
    assert_eq!(linked_fills(&read.document), [(tint.to_string(), 1.0), (long.to_string(), 1.0)], "{:?}", read.warnings);
    let mut inks = ["Gold Ink", long, tint];
    inks.sort_unstable();
    assert_eq!(spot_inks(&read.document), inks, "{:?}", read.warnings);
}

/// The header of the editing data lists more inks than we read, so it doesn't tell that a swatch the
/// palette has as a plain color is an ink. The page's ink of its name keeps its plate, and the plain
/// color, which may be another color, comes in beside it under a free name.
#[test]
fn a_tint_swatch_keeps_its_plate_when_not_all_custom_colors_are_read() {
    let read = page_with_a_tint_swatch("Soft Gold", "Leaf Ink", 1000);
    assert_eq!(linked_fills(&read.document), [("Soft Gold".to_string(), 1.0), ("Leaf Ink".to_string(), 1.0)], "{:?}", read.warnings);
    let spot = |name| read.document.swatch(name).map(|s| s.spot);
    assert_eq!((spot("Soft Gold"), spot("Soft Gold 2")), (Some(true), Some(false)), "{:?}", read.warnings);
}

/// An EPS read as its page, with a rectangle in each of two inks: the spot swatch `tint` that tints
/// another one, and `other`. Its document has `more` unused spot swatches ahead of them.
fn page_with_a_tint_swatch(tint: &str, other: &str, more: usize) -> Imported {
    let mut d = doc_with(|d| {
        let mut rect = |y: f64, name: &str, color: Color| {
            let ink = Paint::Solid { color, swatch: Some(name.into()), tint: 1.0 };
            path(d, shapes::rectangle(Rect::new(20.0, y, 180.0, y + 40.0)), ink, Paint::None, 0.0)
        };
        vec![rect(20.0, tint, GOLD.tinted(0.5)), rect(100.0, other, LEAF)]
    });
    let base = Paint::Solid { color: GOLD.tinted(0.5), swatch: Some("Gold Ink".into()), tint: 0.5 };
    let tint_swatch = Swatch { name: tint.into(), paint: base, global: true, spot: true };
    for group in d.swatch_groups.iter_mut() {
        group.swatches.retain(|s| s.name != tint);
    }
    d.swatches.extend((0..more).map(|i| spot_swatch(&format!("Unused {i}"), LEAF)));
    d.swatches.extend([spot_swatch("Gold Ink", GOLD), tint_swatch, spot_swatch(other, LEAF)]);
    let options = opts(&d);
    let (editing, _) = eps_editing_data(&d, &AiEditingOptions::default(), options.region).unwrap();
    let out = export(&d, &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    // The first two are the page's `%%BoundingBox` and `%%HiResBoundingBox`.
    let resized = text(&out).replacen("BoundingBox: 0 0 200 200\n", "BoundingBox: 0 0 300 250\n", 2);
    let read = import_trusting(resized.as_bytes(), true, true).unwrap();
    assert!(read.warnings.iter().any(|w| w.starts_with("the file's layers weren't read")), "{:?}", read.warnings);
    read
}

/// The page's art that replaces an object drawn differently in the layers links to the ink the
/// editing data has.
#[test]
fn page_art_in_the_layers_of_an_editable_eps_keeps_a_long_named_ink_once() {
    let name = "v".repeat(128);
    // An ink dark enough for the page check to tell its tints apart: a light one's look alike to it.
    let navy = Color::Cmyk { c: 1.0, m: 0.8, y: 0.0, k: 0.4 };
    // The layers have the ink's rectangle at 100%, the page at `tint`.
    let doc = |tint: f32| {
        let mut d = doc_with(|d| {
            let ink = Paint::Solid { color: navy.tinted(tint), swatch: Some(name.clone()), tint };
            let mut rect = |y: f64, fill: Paint| path(d, shapes::rectangle(Rect::new(20.0, y, 180.0, y + 40.0)), fill, Paint::None, 0.0);
            vec![rect(20.0, ink), rect(100.0, Paint::solid(LEAF))]
        });
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        d.swatches.push(spot_swatch(&name, navy));
        d
    };
    let layers = doc(1.0);
    let options = opts(&layers);
    let (editing, _) = eps_editing_data(&layers, &AiEditingOptions::default(), options.region).unwrap();
    let out = export(&doc(0.25), &EpsOptions { editing: Some(editing), ..options }, None, None).unwrap();
    let read = import_trusting(&out.bytes, true, false).unwrap();
    let replaced = "objects that drew differently from the file's own page came in as its art";
    assert!(read.warnings.iter().any(|w| w.starts_with(replaced)), "{:?}", read.warnings);
    assert_eq!(spot_inks(&read.document), [name.as_str()], "{:?}", read.warnings);
    assert_eq!(linked_fills(&read.document), [(name.clone(), 0.25)], "{:?}", read.warnings);
}
