//! Strokes under a matrix that stretches: the matrix applies to the line as well as to the path
//! (ISO 32000-1, 8.4.3.2). A line one weight can draw stays a stroke, and another one comes in as
//! its outline, filled.

use craft_geom::{FillRule, Point, Rect, hit};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::stroke_geometry::stretched::{HAIRLINE, LINE_OUTLINE, MAX_OUTLINED, MEAN_WEIGHTS, STROKED_FILL};
use vectorcraft_doc::{Document, Node, NodeKind, StrokeLayer};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

use super::import_fidelity::stream;
use super::import_lines::outline_under;
use crate::*;

const HELVETICA: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
/// A circle of radius 15 round (25, 50).
const RING: &str = "40 50 m 40 58.28 33.28 65 25 65 c 16.72 65 10 58.28 10 50 c 10 41.72 16.72 35 25 35 c 33.28 35 40 41.72 40 50 c h";

/// A 100 × 100 pt page drawing `content` with `resources`, plus `extra` objects.
fn page(content: &str, resources: &str, extra: &[&str]) -> Vec<u8> {
    pdf_with(&[PdfPage { resources: resources.into(), ..PdfPage::new(100.0, 100.0, content) }], extra, None)
}

fn read(content: &str) -> ImportReport {
    import_with_report(&page(content, "", &[]), &ImportOptions::default()).unwrap()
}

fn all(d: &Document) -> Vec<Node> {
    let mut out = vec![];
    d.walk(|n| out.push(n.clone()));
    out
}

/// The objects that aren't groups or clipping paths.
fn objects(d: &Document) -> Vec<Node> {
    all(d).into_iter().filter(|n| !n.is_container() && !matches!(n.kind, NodeKind::Path { clipping: true, .. })).collect()
}

fn stroke(n: &Node) -> Option<&StrokeLayer> {
    n.appearance.stroke()
}

/// Is `n` the outline of a line: filled, not stroked, and named so?
fn is_outline(n: &Node) -> bool {
    n.name.as_deref() == Some(LINE_OUTLINE) && n.appearance.fill().is_some() && stroke(n).is_none()
}

fn filled_at(n: &Node, x: f64, y: f64) -> bool {
    hit::fill_contains(&n.path_data().unwrap().to_bezpath(), FillRule::NonZero, Point::new(x, y))
}

fn near(n: &Node, want: Rect) -> bool {
    let b = n.geometric_bounds().unwrap();
    [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].iter().all(|v| v.abs() < 0.05)
}

#[test]
fn a_ring_stretched_wide_is_thick_at_its_sides_and_thin_above_and_below() {
    let r = read(&format!("1 0 0 RG 4 w q 2 0 0 1 0 0 cm {RING} S Q"));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let o = objects(&r.document);
    let [ring] = &o[..] else { panic!("one object: {o:?}") };
    assert!(is_outline(ring), "{ring:?}");
    assert_eq!(ring.appearance.fill().unwrap().paint, Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    // 4 pt either side of the ellipse at its sides, 2 pt above and below.
    assert!(near(ring, Rect::new(16.0, 33.0, 84.0, 67.0)), "{:?}", ring.geometric_bounds());
    assert!(filled_at(ring, 83.5, 50.0) && filled_at(ring, 76.5, 50.0) && !filled_at(ring, 75.5, 50.0), "a side");
    assert!(filled_at(ring, 50.0, 33.5) && filled_at(ring, 50.0, 36.5) && !filled_at(ring, 50.0, 37.5), "the top");
}

#[test]
fn straight_lines_along_the_stretch_and_across_it_stay_strokes_of_their_own_weight() {
    let r = read("0 G 2 w [3 1] 1 d q 4 0 0 1 0 0 cm 10 10 m 10 90 l S 5 50 m 20 50 l S Q");
    let o = objects(&r.document);
    let strokes: Vec<_> = o.iter().filter_map(stroke).collect();
    let [upright, level] = &strokes[..] else { panic!("two strokes: {o:?}") };
    let is = |st: &StrokeLayer, width: f64, dash: [f64; 3]| {
        let d = st.dash.as_ref().unwrap();
        (st.width - width).abs() < 1e-6
            && d.pattern.len() == 2
            && [d.pattern[0], d.pattern[1], d.offset].iter().zip(dash).all(|(a, b)| (a - b).abs() < 1e-6)
    };
    assert!(is(upright, 8.0, [3.0, 1.0, 1.0]), "{upright:?}");
    assert!(is(level, 2.0, [12.0, 4.0, 4.0]), "{level:?}");
}

#[test]
fn caps_dashes_and_slants_stretch_with_the_line() {
    // Dashes 20 pt long and 20 pt apart, each with a cap of 4 pt.
    let r = read("0 G 2 w 2 J [5 5] 0 d q 4 0 0 1 0 0 cm 5 50 m 20 50 l S Q");
    let line = &objects(&r.document)[0];
    assert!(is_outline(line) && near(line, Rect::new(16.0, 49.0, 84.0, 51.0)), "{line:?}");
    assert!(filled_at(line, 43.5, 50.0) && !filled_at(line, 50.0, 50.0) && filled_at(line, 56.5, 50.0));
    // The phase starts the line 3 pt into its first dash, which ends 8 pt on.
    let r = read("0 G 2 w 2 J [5 5] 3 d q 4 0 0 1 0 0 cm 5 50 m 20 50 l S Q");
    let line = &objects(&r.document)[0];
    assert!(filled_at(line, 31.5, 50.0) && !filled_at(line, 38.0, 50.0) && filled_at(line, 44.5, 50.0), "{line:?}");
    // A slant cuts the ends of a line at an angle.
    let r = read("0 G 2 w q 1 0 1 1 0 0 cm 0 50 m 20 50 l S Q");
    let line = &objects(&r.document)[0];
    assert!(is_outline(line) && near(line, Rect::new(49.0, 49.0, 71.0, 51.0)), "{line:?}");
    // A line that lies in a gap of its dashes paints nothing.
    let r = read("0 g 0 0 10 10 re f 0 G 2 w 1 J [5 100] 10 d q 4 0 0 1 0 0 cm 0 50 m 20 50 l S Q");
    assert_eq!(objects(&r.document).len(), 1, "{:?}", objects(&r.document));
}

#[test]
fn a_line_without_a_visible_stretch_stays_a_stroke() {
    let curve = "10 10 m 10 40 40 40 40 10 c S";
    // Turned and mirrored; nearly even, as drafting programs write a matrix; a hairline, which is
    // as wide as the device draws; and lines thinner than a hairline in some direction.
    for (body, want) in [
        ("2 w 0 -2 -2 0 100 100 cm", 4.0),
        ("2 w 2 0 0 2.004 0 0 cm", 4.004),
        ("0 w 2 0 0 1 0 0 cm", HAIRLINE),
        ("0.05 w 2.25 0 0 1 0 0 cm", 0.075),
        ("0.2 w 2.25 0 0 1 0 0 cm", 0.3),
    ] {
        let r = read(&format!("0 G q {body} {curve} Q"));
        let o = objects(&r.document);
        assert!(stroke(&o[0]).is_some_and(|st| (st.width - want).abs() < 1e-5), "{body}: {o:?}");
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    }
}

#[test]
fn a_shape_filled_and_stroked_under_a_stretch_is_its_fill_and_the_lines_outline() {
    let r = read("1 0 0 rg 0 0 1 RG 2 w q 4 0 0 1 0 0 cm 5 20 15 60 re B Q");
    let o = objects(&r.document);
    let [inside, line] = &o[..] else { panic!("a fill and an outline: {o:?}") };
    assert!(stroke(inside).is_none() && near(inside, Rect::new(20.0, 20.0, 80.0, 80.0)), "{inside:?}");
    assert!(is_outline(line) && near(line, Rect::new(16.0, 19.0, 84.0, 81.0)), "{line:?}");
    assert_eq!(line.appearance.fill().unwrap().paint, Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    // The fill's name tells that the outline after it is its stroke. One under the line of another
    // path has none.
    assert_eq!(inside.name.as_deref(), Some(STROKED_FILL));
    let r = read("0 g 2 w q 4 0 0 1 0 0 cm 5 20 15 60 re f 6 30 10 40 re S Q");
    let o = objects(&r.document);
    let [apart, line] = &o[..] else { panic!("a fill and an outline: {o:?}") };
    assert!(apart.name.is_none() && is_outline(line), "{o:?}");
}

/// A page cropped to its art is measured along the paths of its lines, whichever way a line is drawn,
/// in a group too.
#[test]
fn a_page_cropped_to_its_art_is_measured_without_the_weight_of_lines() {
    let resources = format!("/XObject << /X0 {} 0 R >> /ExtGState << /GS << /ca 0.5 /CA 0.5 >> >>", first_extra(1));
    for weight in [4, 0] {
        let ring = format!("0 G 0 g 20 45 5 5 re f 2 0 0 1 0 0 cm {weight} w {RING} S");
        let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>", &ring);
        for content in [ring.as_str(), "/GS gs /X0 Do"] {
            let bytes = page(content, &resources, &[&form]);
            let d = import_with_report(&bytes, &ImportOptions { crop: CropTo::Bounding, ..Default::default() }).unwrap().document;
            assert_eq!(objects(&d).iter().filter(|n| is_outline(n)).count(), usize::from(weight > 0), "{content}");
            let art = d.artboards[0].rect;
            assert!((art.width() - 60.0).abs() < 0.05 && (art.height() - 30.0).abs() < 0.05, "{content}: {art:?}");
        }
    }
}

/// So is one with a line in a glyph whose font draws it with page content (Type 3).
#[test]
fn a_page_cropped_to_a_drawn_glyph_is_measured_without_the_weight_of_its_lines() {
    let n = first_extra(1);
    let glyph = stream("", "10 0 d0 0 G 2 0 0 1 0 0 cm 0.4 w 1 1 m 1 9 3 9 4 1 c S");
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /A {} 0 R >> \
         /Encoding << /Type /Encoding /Differences [65 /A] >> /FirstChar 65 /LastChar 65 /Widths [10] /Resources << >> >>",
        n + 1
    );
    let bytes = page("BT /T3 40 Tf 10 20 Td (A) Tj ET", &format!("/Font << /T3 {n} 0 R >>"), &[&font, &glyph]);
    let d = import_with_report(&bytes, &ImportOptions { crop: CropTo::Bounding, ..Default::default() }).unwrap().document;
    let o = objects(&d);
    assert!(o.len() == 1 && is_outline(&o[0]), "{o:?}");
    // The curve is 6 by 6 units of the glyph, 4 pt each.
    let art = d.artboards[0].rect;
    assert!((art.width() - 24.0).abs() < 0.05 && (art.height() - 24.0).abs() < 0.05, "{art:?}");
}

/// Strokes on the glyphs of type are its stroke when the limit on outlines is reached among them:
/// one is then an outline, and the next a stroke of the mean weight.
#[test]
fn strokes_on_type_are_its_stroke_across_the_limit_on_outlines() {
    let line = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", &unpainted(1000));
    let on = |c: char, x: f64| format!("q 2.25 0 0 1 0 0 cm 0 0 1 RG 0.5 w {}Q ", outline_under(c, x, 50.0, 2.25));
    let (h, i) = (on('H', 10.0), on('i', 10.0 + 0.722 * 24.0));
    let content = format!("BT 1 0 0 rg /F1 24 Tf 10 50 Td (Hi) Tj ET {h}{}{i}", "/X0 Do ".repeat(uses_to_the_limit(1000)));
    let r =
        import_with_report(&page(&content, &format!("{HELVETICA} /XObject << /X0 {} 0 R >>", first_extra(1)), &[&line]), &ImportOptions::default())
            .unwrap();
    assert!(r.warnings.iter().any(|w| w == MEAN_WEIGHTS), "the limit is reached: {:?}", r.warnings);
    let o = objects(&r.document);
    assert!(o.len() == 1 && matches!(o[0].kind, NodeKind::Text(_)), "{o:?}");
    assert!(stroke(&o[0]).is_some_and(|st| (st.width - 0.75).abs() < 1e-6), "{o:?}");
}

/// The stroke that type takes from outlined lines overprints as they do: not on a page whose
/// overprint can't be read (its first shading is none the interpreter draws).
#[test]
fn strokes_on_type_overprint_as_their_outlines_do() {
    let on = |c: char, x: f64| format!("q 2.25 0 0 1 0 0 cm 0 0 1 RG 0.5 w {}Q ", outline_under(c, x, 50.0, 2.25));
    let strokes = format!("{}{}", on('H', 10.0), on('i', 10.0 + 0.722 * 24.0));
    let resources = format!("{HELVETICA} /ExtGState << /On << /OP true /op true /OPM 1 >> >> /Shading << /Sh0 << /ShadingType 99 >> >>");
    for (first, overprints) in [("", true), ("/Sh0 sh ", false)] {
        let content = format!("{first}BT 1 0 0 rg /F1 24 Tf 10 50 Td (Hi) Tj ET /On gs {strokes}");
        let r = import_with_report(&page(&content, &resources, &[]), &ImportOptions::default()).unwrap();
        assert_eq!(r.warnings.iter().any(|w| w.contains("overprint")), !overprints, "{first}: {:?}", r.warnings);
        let o = objects(&r.document);
        assert!(o.len() == 1 && matches!(o[0].kind, NodeKind::Text(_)), "{first}: {o:?}");
        assert_eq!(stroke(&o[0]).map(|st| st.overprint), Some(overprints), "{first}: {o:?}");
    }
}

/// The matrix a line is drawn under includes that of the form it is in, a soft mask applies to the
/// outline, and a gradient that ends inside the line's outline is cut off there.
#[test]
fn forms_soft_masks_and_gradients_apply_to_the_outline() {
    let extra = first_extra(1);
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Matrix [2 0 0 1 0 0]", &format!("0 G 4 w {RING} S"));
    let mask = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >>", "1 g 0 0 50 100 re f");
    let resources = format!(
        "/XObject << /X0 {extra} 0 R >> /ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity /G {} 0 R >> /CA 0.5 >> >> \
         /Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [20 0 80 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >>",
        extra + 1
    );
    let open = |content: &str| import(&page(content, &resources, &[&form, &mask])).unwrap();
    let d = open("/X0 Do");
    let o = objects(&d);
    assert!(o.len() == 1 && is_outline(&o[0]) && near(&o[0], Rect::new(16.0, 33.0, 84.0, 67.0)), "{o:?}");
    let d = open(&format!("/GS gs 0 G 4 w q 2 0 0 1 0 0 cm {RING} S Q"));
    let o = objects(&d);
    let line = o.iter().find(|n| is_outline(n)).unwrap_or_else(|| panic!("an outline: {o:?}"));
    // A plain color's opacity is read with the color, in 8 bits.
    let half = 128.0 / 255.0;
    assert!((line.opacity * line.appearance.fill().unwrap().opacity - half).abs() < 1e-3, "the stroke's opacity: {line:?}");
    assert!(all(&d).iter().any(|n| n.extras().mask.is_some()), "{:?}", all(&d));
    let d = open(&format!("/Pattern CS /P0 SCN 4 w q 2 0 0 1 0 0 cm {RING} S Q"));
    let nodes = all(&d);
    let line = nodes.iter().find(|n| is_outline(n)).unwrap_or_else(|| panic!("an outline: {nodes:?}"));
    assert!(matches!(line.appearance.fill().unwrap().paint, Paint::Gradient(_)), "{line:?}");
    let cut = nodes.iter().find(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).expect("a clip where the gradient ends");
    let b = cut.geometric_bounds().unwrap();
    assert!((b.x0 - 20.0).abs() < 0.05 && (b.x1 - 80.0).abs() < 0.05, "{b:?}");
}

/// A line in the cell of a pattern that is placed enlarged is judged by the size it is shown at, so
/// a pattern shown at two sizes is two swatches when its lines depend on it.
#[test]
fn a_line_in_an_enlarged_pattern_is_judged_by_the_size_it_is_shown_at() {
    let extra = first_extra(1);
    let swatches = |cell: &str, uses: &str| {
        let pattern = stream("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Resources << >>", cell);
        // A pattern used in a form is placed by the matrix the form is drawn under.
        let form = stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /Pattern << /P0 {extra} 0 R >> >>"),
            "/Pattern cs /P0 scn 0 0 1 1 re f",
        );
        let bytes = page(uses, &format!("/XObject << /X0 {} 0 R >>", extra + 1), &[&pattern, &form]);
        import(&bytes).unwrap().patterns.iter().map(|p| p.art[0].as_ref().clone()).collect::<Vec<_>>()
    };
    let line = "0 G 0.1 w 2 0 0 1 0 0 cm 0.1 0.1 m 0.4 0.9 l S";
    let (small, large) = ("/X0 Do", "q 100 0 0 100 0 0 cm /X0 Do Q");
    let both = swatches(line, &format!("{small} {large} {small} {large}"));
    let [at_1, at_100] = &both[..] else { panic!("two swatches: {both:?}") };
    assert!(stroke(at_1).is_some(), "0.2 pt at its widest: {at_1:?}");
    assert!(is_outline(at_100), "{at_100:?}");
    assert_eq!(swatches("0 g 0 0 0.5 0.5 re f", &format!("{small} {large}")).len(), 1, "a fill is drawn alike at any size");
}

/// A stroked glyph is judged by its own size, not by that of the pattern the next glyph is filled
/// with.
#[test]
fn a_stroked_glyph_before_one_filled_with_an_enlarged_pattern_keeps_its_weight() {
    let pattern = stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /Matrix [100 0 0 100 0 0] /Resources << >>",
        "0 g 0 0 0.5 0.5 re f",
    );
    let resources = format!("{HELVETICA} /Pattern << /P0 {} 0 R >>", first_extra(1));
    // 0.8 pt wide in one direction and 0.2 pt in the other: too thin to outline.
    let content = "q 4 0 0 1 0 0 cm 0 0 1 RG 0.2 w BT /F1 24 Tf 1 Tr 2 40 Td (I) Tj ET Q \
                   BT /Pattern cs /P0 scn /F1 24 Tf 60 40 Td (I) Tj ET";
    let bytes = page(content, &resources, &[&pattern]);
    let d = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap().document;
    let o = objects(&d);
    let [stroked, filled] = &o[..] else { panic!("two glyphs: {o:?}") };
    assert!(stroke(stroked).is_some_and(|st| (st.width - 0.4).abs() < 1e-6), "{stroked:?}");
    assert!(matches!(filled.appearance.fill().unwrap().paint, Paint::Pattern { .. }), "{filled:?}");
}

/// Entries of the dash pattern of [`unpainted`]: the most the import keeps of one.
const UNPAINTED_DASHES: usize = 64;

/// `subpaths` short lines, each in the first gap of a dash pattern of [`UNPAINTED_DASHES`] entries:
/// outlined, they take a step for each entry and paint nothing.
fn unpainted(subpaths: usize) -> String {
    format!("0 G 2 w [{}] 10 d 2 0 0 1 0 0 cm {}S", "1 1000 ".repeat(UNPAINTED_DASHES / 2), "0 50 m 5 55 l ".repeat(subpaths))
}

/// How many times [`unpainted`] lines of `subpaths` are drawn to reach the limit on outlines, and no
/// more: past it they are strokes of the mean weight. Each counts its two points and its dashes.
fn uses_to_the_limit(subpaths: usize) -> usize {
    MAX_OUTLINED.div_ceil(subpaths * (2 + UNPAINTED_DASHES))
}

/// Lines that paint nothing count toward the limit on outlines too.
#[test]
fn lines_that_paint_nothing_reach_the_limit_on_outlines() {
    let ring = format!("0 G 4 w q 2.25 0 0 1 0 0 cm {RING} S Q");
    let line = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", &unpainted(1000));
    let open = |uses: usize| {
        let bytes = page(&format!("{}{ring}", "/X0 Do ".repeat(uses)), &format!("/XObject << /X0 {} 0 R >>", first_extra(1)), &[&line]);
        import_with_report(&bytes, &ImportOptions::default()).unwrap()
    };
    let r = open(1);
    let o = objects(&r.document);
    assert!(o.len() == 1 && is_outline(&o[0]) && r.warnings.is_empty(), "{o:?} {:?}", r.warnings);
    let r = open(uses_to_the_limit(1000));
    let o = objects(&r.document);
    assert!(o.len() == 1 && stroke(&o[0]).is_some_and(|st| (st.width - 6.0).abs() < 1e-6), "{o:?}");
    assert!(r.warnings.iter().any(|w| w == MEAN_WEIGHTS), "{:?}", r.warnings);
}

/// A pattern used many times at two sizes is read a few times at each, though its lines make two
/// swatches of it: reading its cell at each use would reach the limit on outlines.
#[test]
fn a_pattern_used_often_at_two_sizes_is_not_read_at_each_use() {
    let extra = first_extra(1);
    let cell = format!("0 g 0 0 50 50 re f {}", unpainted(400));
    let pattern = stream("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 100 100] /XStep 100 /YStep 100 /Resources << >>", &cell);
    let form = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /Pattern << /P0 {extra} 0 R >> >>"),
        "/Pattern cs /P0 scn 0 0 10 10 re f",
    );
    let uses = "/X0 Do q 4 0 0 4 0 0 cm /X0 Do Q ".repeat(100);
    let bytes = page(&format!("{uses}0 G 4 w q 2 0 0 1 0 0 cm {RING} S Q"), &format!("/XObject << /X0 {} 0 R >>", extra + 1), &[&pattern, &form]);
    let r = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(r.document.patterns.len(), 2, "a swatch for each size");
    assert!(objects(&r.document).last().is_some_and(is_outline), "the ring after them: {:?}", r.warnings);
}

/// Glyphs stroked under a matrix that stretches are the outlines of their lines when text comes in
/// as paths. Live type has a stroke of one weight.
#[test]
fn stroked_text_is_outlined_as_paths_and_has_one_weight_as_type() {
    let text = "0 0 1 RG 1 0 0 rg 1 w q 2.25 0 0 1 0 0 cm BT /F1 24 Tf 2 Tr 5 40 Td (I) Tj ET Q";
    let bytes = page(text, HELVETICA, &[]);
    let paths = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap().document;
    let o = objects(&paths);
    let [filled, stroked] = &o[..] else { panic!("the glyph filled, then its line: {o:?}") };
    assert!(is_glyph_outlines(filled) && is_glyph_outlines(stroked), "{o:?}");
    assert!(stroke(stroked).is_none() && is_glyph_line_outlines(stroked) && !is_glyph_line_outlines(filled), "{o:?}");
    let (a, b) = (filled.geometric_bounds().unwrap(), stroked.geometric_bounds().unwrap());
    assert!((a.x0 - b.x0 - 1.125).abs() < 0.05 && (a.y0 - b.y0 - 0.5).abs() < 0.05, "{a:?} {b:?}");
    let live = import(&bytes).unwrap();
    let o = objects(&live);
    let [Node { kind: NodeKind::Text(t), .. }] = &o[..] else { panic!("one line of type: {o:?}") };
    assert!((t.first_style().stroke_width - 1.5).abs() < 1e-6, "{:?}", t.first_style());
}

/// A line whose outline would be too large keeps a stroke of the mean weight, with a note, and so
/// does every line when the caller asks for no outlines, without one.
#[test]
fn lines_too_large_to_outline_and_outlines_turned_off_keep_a_mean_weight() {
    let curves = "5 80 20 80 20 50 c 20 20 5 20 5 50 c ".repeat(10_000);
    for line in ["1 w 1 J [0.0001 0.0001] 0 d q 4 0 0 1 0 0 cm 1 50 m 24 50 l", &format!("1 w q 4 0 0 1 0 0 cm 5 50 m {curves}")] {
        let r = read(&format!("0 G {line} S Q"));
        assert!(stroke(&objects(&r.document)[0]).is_some_and(|st| (st.width - 2.0).abs() < 1e-6), "a stroke of 2 pt");
        assert!(r.warnings.iter().any(|w| w == MEAN_WEIGHTS), "{:?}", r.warnings);
    }
    let bytes = page(&format!("0 G 4 w q 2.25 0 0 1 0 0 cm {RING} S Q"), "", &[]);
    let r = import_with_report(&bytes, &ImportOptions { line_outlines: false, ..Default::default() }).unwrap();
    assert!(stroke(&objects(&r.document)[0]).is_some_and(|st| (st.width - 6.0).abs() < 1e-6), "{:?}", objects(&r.document));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}
