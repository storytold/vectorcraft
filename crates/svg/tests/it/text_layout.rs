//! Laid-out type in SVG: every line of area type is its own positioned `<tspan>`, rich text keeps
//! its leading, baseline shift, scaling and kerning, and a renderer with the same font draws the
//! export where the canvas draws the text.

use craft_svg::tree::usvg;
use skrifa::raw::TableProvider;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathData, Point, Rect, shapes};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{CharStyle, Document, Justify, Node, NodeKind, TextKind, TextObject, TextRun};
use vectorcraft_svg::{ExportOptions, export};
use vectorcraft_testkit::raster::{assert_similar, render_artboard};

fn style(size: f64) -> CharStyle {
    CharStyle { size, fill: Paint::solid(Color::BLACK), ..CharStyle::default() }
}

/// Area type `w` wide at (20, 20) in a 300 × 200 document.
fn area_doc(runs: Vec<TextRun>, w: f64, justify: Justify) -> Document {
    area_doc_justified(runs, w, justify, vectorcraft_doc::JustificationOptions::default())
}

/// [`area_doc`] with the paragraph's Justification options `j`.
fn area_doc_justified(runs: Vec<TextRun>, w: f64, justify: Justify, j: vectorcraft_doc::JustificationOptions) -> Document {
    let mut t = TextObject::point(Point::new(20.0, 20.0), "", style(12.0));
    t.runs = runs;
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, w, 160.0)) };
    t.para.justify = justify;
    t.para.justification = j;
    let mut d = Document::new(300.0, 200.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

fn run(text: &str, st: CharStyle) -> TextRun {
    TextRun { text: text.into(), style: st, inline: None }
}

#[test]
fn run_decorations_do_not_spread_to_other_runs_after_empty_runs() {
    assert_run_decorations(false);
}

#[test]
fn path_run_decorations_do_not_spread_to_other_runs_after_empty_runs() {
    assert_run_decorations(true);
}

fn assert_run_decorations(on_path: bool) {
    for fewer_tspans in [false, true] {
        for leading_empty in [false, true] {
            for (first, second) in [
                ((true, false), (false, false)),
                ((false, true), (false, false)),
                ((true, true), (true, false)),
                ((false, false), (true, true)),
                ((true, true), (true, true)),
                ((false, false), (false, false)),
            ] {
                let decorated = |(underline, strikethrough)| CharStyle { underline, strikethrough, ..style(12.0) };
                let mut t = TextObject::point(Point::new(20.0, 50.0), "", style(12.0));
                t.runs.clear();
                if leading_empty {
                    t.runs.push(run("", style(12.0)));
                }
                t.runs.extend([run("Alpha", decorated(first)), run("Beta", decorated(second))]);
                if on_path {
                    let mut path = BezPath::new();
                    path.move_to((20.0, 50.0));
                    path.line_to((280.0, 50.0));
                    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&path), start: 0.0, end: None };
                }
                let mut d = Document::new(300.0, 200.0);
                let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
                d.insert(Some(d.layers[0].id), 0, n).unwrap();
                let svg = export(&d, &ExportOptions { fewer_tspans, ..Default::default() });
                // The canvas draws no line on a path to give the thickness and place of.
                let (under, lined) = (first.0 || second.0, first != (false, false) || second != (false, false));
                assert_eq!(svg.contains("text-decoration-thickness"), lined && !on_path, "path={on_path}, fewer={fewer_tspans}: {svg}");
                assert_eq!(svg.contains("text-underline-offset"), under && !on_path, "path={on_path}, fewer={fewer_tspans}: {svg}");
                let xml = usvg::roxmltree::Document::parse(&svg).unwrap();
                for (content, (underline, strike)) in [("A", first), ("B", second)] {
                    let text = xml
                        .descendants()
                        .find(|n| n.is_text() && n.text().is_some_and(|text| text.contains(content)))
                        .unwrap_or_else(|| panic!("written live run containing {content}: {svg}"));
                    // SVG decorations from any ancestor keep applying even when a descendant
                    // sets text-decoration="none". Check the effective decoration of each run.
                    for (token, expected) in [("underline", underline), ("line-through", strike)] {
                        let present = text
                            .ancestors()
                            .any(|n| n.attribute("text-decoration").is_some_and(|value| value.split_whitespace().any(|part| part == token)));
                        assert_eq!(present, expected, "{content} {token}, path={on_path}, fewer={fewer_tspans}, empty={leading_empty}: {svg}");
                    }
                }
            }
        }
    }
}

/// The `<tspan …>` start tags.
fn tspans(svg: &str) -> Vec<&str> {
    svg.match_indices("<tspan").map(|(i, _)| &svg[i..i + svg[i..].find('>').unwrap()]).collect()
}

fn attr(tag: &str, name: &str) -> Option<f64> {
    let k = format!(" {name}=\"");
    let i = tag.find(&k)? + k.len();
    tag[i..i + tag[i..].find('"')?].parse().ok()
}

#[test]
fn wrapped_lines_get_one_tspan_each() {
    let d = area_doc(vec![run("alpha beta gamma delta epsilon zeta", style(12.0))], 70.0, Justify::Left);
    let svg = export(&d, &ExportOptions::default());
    let tags = tspans(&svg);
    let ys: Vec<f64> = tags.iter().map(|t| attr(t, "y").expect("each line is placed")).collect();
    assert!(ys.len() >= 3, "the text wraps: {svg}");
    assert!(ys.windows(2).all(|w| w[1] > w[0]), "baselines go down: {ys:?}");
    // Auto leading: 120 % of the size between baselines.
    assert!((ys[1] - ys[0] - 14.4).abs() < 0.01, "{ys:?}");
    assert!(tags.iter().all(|t| attr(t, "x") == Some(0.0)), "left aligned at the frame's edge: {svg}");
    // Reading it back gives a line per baseline, starting at the first baseline.
    let back = vectorcraft_svg::import(&svg).unwrap();
    let text = back.layers[0].children().unwrap().iter().find_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.clone()) } else { None }).unwrap();
    assert_eq!(text.plain_text().lines().count(), ys.len(), "{:?}", text.plain_text());
    assert!((text.xf.translation().y - (20.0 + ys[0])).abs() < 0.01);
    // Centred lines are anchored at the frame's centre, so they stay centred in any font.
    let svg = export(&area_doc(vec![run("alpha beta gamma delta", style(12.0))], 70.0, Justify::Center), &ExportOptions::default());
    assert!(svg.contains("text-anchor=\"middle\""), "{svg}");
    assert!(tspans(&svg).iter().all(|t| (attr(t, "x").unwrap() - 35.0).abs() < 0.01), "{svg}");
    // Left-aligned (and justified) lines are placed absolutely.
    assert!(!export(&d, &ExportOptions::default()).contains("text-anchor"));
}

#[test]
fn vertically_aligned_area_type_exports_where_it_is_drawn() {
    let top = area_doc(vec![run("alpha beta", style(12.0))], 200.0, Justify::Left);
    let mut centred = top.clone();
    let id = centred.layers[0].children().unwrap()[0].id;
    if let Some(NodeKind::Text(t)) = centred.node_mut(id).map(|n| &mut n.kind) {
        t.area.vertical_align = vectorcraft_doc::VerticalAlign::Center;
    }
    let y = |d: &Document| attr(tspans(&export(d, &ExportOptions::default()))[0], "y").unwrap();
    let (yt, yc) = (y(&top), y(&centred));
    // The 160 pt frame holds one 12 pt line: centring moves it down about (160 - 14.4) / 2.
    assert!(yc - yt > 60.0 && yc - yt < 80.0, "{yt} → {yc}");
}

#[test]
fn rich_text_writes_spacing_shift_and_scale() {
    let shifted = CharStyle { baseline_shift: 4.0, ..style(12.0) };
    let wide = CharStyle { h_scale: 150.0, ..style(12.0) };
    let kerned = CharStyle { tracking: 50.0, kerning: Some(-20.0), ..style(12.0) };
    let tall = CharStyle { v_scale: 200.0, h_scale: 200.0, leading: Some(30.0), ..style(12.0) };
    let d = area_doc(
        vec![run("Base ", style(12.0)), run("up ", shifted), run("wide ", wide), run("kern\n", kerned), run("tall", tall)],
        280.0,
        Justify::Left,
    );
    let svg = export(&d, &ExportOptions::default());
    let tags = tspans(&svg);
    assert_eq!(tags.len(), 5, "{svg}");
    assert_eq!(attr(tags[1], "dy"), Some(-4.0), "baseline shift: {}", tags[1]);
    assert!(attr(tags[2], "textLength").is_some() && tags[2].contains("lengthAdjust=\"spacingAndGlyphs\""), "{}", tags[2]);
    assert!(tags[3].contains("letter-spacing=\"0.36\"") && tags[3].contains("font-kerning:none"), "tracking + kerning: {}", tags[3]);
    assert!(tags[4].contains("font-size=\"24\"") && attr(tags[4], "textLength").is_none(), "uniform scale is the size: {}", tags[4]);
    assert!((attr(tags[4], "y").unwrap() - attr(tags[0], "y").unwrap() - 30.0).abs() < 0.01, "leading");
    // Segments on one baseline share its y; the shifted one is placed with dy.
    assert_eq!(attr(tags[1], "y"), attr(tags[0], "y"));
}

/// The space before a line's first character (`kerningBefore`, #5111) moves the line's first
/// `<tspan>` to where the character is drawn, left aligned or anchored at a centred line's centre.
#[test]
fn the_space_before_a_lines_first_character_moves_its_tspan() {
    let before = CharStyle { kerning_before: 250.0, ..style(12.0) };
    // 250/1000 em of 12 pt: 3 pt. The second paragraph's first character takes it too; the "O" after
    // the first "H" is inside its line, so its value does nothing.
    let runs = vec![run("HO", before.clone()), run("H\n", style(12.0)), run("H", before.clone()), run("O", style(12.0))];
    let svg = export(&area_doc(runs, 200.0, Justify::Left), &ExportOptions::default());
    // The first <tspan> on each baseline.
    let mut starts: Vec<(f64, f64)> = vec![];
    for t in tspans(&svg) {
        let (x, y) = (attr(t, "x").unwrap(), attr(t, "y").unwrap());
        if starts.last().is_none_or(|&(_, last)| last != y) {
            starts.push((x, y));
        }
    }
    assert_eq!(starts.iter().map(|s| s.0).collect::<Vec<_>>(), vec![3.0, 3.0], "{svg}");
    // Centred, the line is 3 pt longer and the anchor sits at the middle of what a reader draws.
    let svg = export(&area_doc(vec![run("H", before.clone()), run("OH", style(12.0))], 200.0, Justify::Center), &ExportOptions::default());
    let x = tspans(&svg).iter().find_map(|t| attr(t, "x")).unwrap();
    assert!((x - 101.5).abs() < 0.01, "{svg}");
    // A justified line, which a reader's own advances place word by word, starts there too.
    let words = vec![run("H", before.clone()), run("OH OH OH OH OH OH OH OH OH OH", style(12.0))];
    let svg = export(&area_doc(words, 90.0, Justify::JustifyLeft), &ExportOptions::default());
    assert_eq!(attr(tspans(&svg)[0], "x"), Some(3.0), "{svg}");
    // A soft hyphen draws nothing at the line's start and takes no space.
    let svg = export(&area_doc(vec![run("\u{ad}HO", before)], 200.0, Justify::Left), &ExportOptions::default());
    assert_eq!(attr(tspans(&svg)[0], "x"), Some(0.0), "{svg}");
}

/// On a path, the space before the first character is its `dx` along the path. One before a
/// character after a line break, which the `<textPath>` can't write, is kept as outlines.
#[test]
fn the_space_before_the_first_character_on_a_path_is_its_dx() {
    let doc = |runs: Vec<TextRun>| {
        let mut t = TextObject::point(Point::ZERO, "", style(12.0));
        t.runs = runs;
        let mut line = BezPath::new();
        line.move_to((20.0, 100.0));
        line.line_to((280.0, 100.0));
        t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
        let mut d = Document::new(300.0, 200.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        vectorcraft_svg::export_full(&d, &ExportOptions::default(), None)
    };
    let before = CharStyle { kerning_before: 250.0, ..style(12.0) };
    let out = doc(vec![run("HO", before.clone()), run("H", style(12.0))]);
    let tags = tspans(&out.svg);
    assert!(out.svg.contains("<textPath"), "{}", out.svg);
    assert_eq!((attr(tags[0], "dx"), attr(tags[1], "dx")), (Some(3.0), None), "{}", out.svg);
    let out = doc(vec![run("HO\n", style(12.0)), run("H", before.clone())]);
    assert!(!out.svg.contains("<textPath") && out.warnings.iter().any(|w| w.contains("line break")), "{:?}", out.warnings);
    // A soft hyphen draws nothing and takes no space, at the start and after a line break.
    let out = doc(vec![run("\u{ad}HO\n", before.clone()), run("\u{ad}H", before.clone())]);
    assert!(out.svg.contains("<textPath") && out.warnings.is_empty(), "{:?}: {}", out.warnings, out.svg);
    assert_eq!(tspans(&out.svg).iter().map(|t| attr(t, "dx")).collect::<Vec<_>>(), [None, None], "{}", out.svg);
    // The space of a character XML can't hold goes to the first one the file has.
    let out = doc(vec![run("\u{3}", before), run("H", style(12.0))]);
    assert_eq!(tspans(&out.svg).iter().map(|t| attr(t, "dx")).collect::<Vec<_>>(), [None, Some(3.0)], "{}", out.svg);
}

/// Insert Aki: each character the layout moves by its Aki starts a `<tspan>` where the character is
/// drawn, so a reader draws the text where the canvas does, on left-aligned, centered and
/// right-aligned lines and with fewer `<tspan>`s asked for too. On a path the type is outlined.
#[test]
fn insert_aki_places_each_moved_character() {
    // 250/1000 em of 12 pt before the O (3 pt) and 500/1000 after it (6 pt), then a run with Aki
    // after every character, and a second line.
    let spaced = CharStyle { aki_left: 250.0, aki_right: 500.0, ..style(12.0) };
    let runs = vec![run("H", style(12.0)), run("O", spaced), run("H ", style(12.0)), run("OHO\nHO", CharStyle { aki_right: 500.0, ..style(12.0) })];
    // A centered or right-aligned line whose characters the Aki moves is placed segment by
    // segment, not anchored.
    for justify in [Justify::Center, Justify::Right] {
        assert_drawn_in_place(&area_doc(runs.clone(), 200.0, justify));
    }
    let d = area_doc(runs, 200.0, Justify::Left);
    assert_drawn_in_place(&d);
    let plain = tspans(&export(&area_doc(vec![run("HOH OHO\nHO", style(12.0))], 200.0, Justify::Left), &ExportOptions::default())).len();
    let fewer = tspans(&export(&d, &ExportOptions { fewer_tspans: true, ..Default::default() })).len();
    assert!(fewer > plain, "each moved character is placed with fewer tspans too: {plain} {fewer}");
    let mut t = TextObject::point(Point::ZERO, "", style(12.0));
    t.runs = vec![run("HO", CharStyle { aki_left: 250.0, ..style(12.0) })];
    let mut line = BezPath::new();
    line.move_to((20.0, 100.0));
    line.line_to((280.0, 100.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    let mut d = Document::new(300.0, 200.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
    assert!(!out.svg.contains("<textPath") && out.warnings.iter().any(|w| w.contains("Insert Aki")), "{:?}", out.warnings);
}

/// Tsume: each character the layout moves by its Tsume starts a `<tspan>` where the character is
/// drawn, so a reader draws the text where the canvas does, with fewer `<tspan>`s asked for too.
/// On a path the type is outlined.
#[test]
fn tsume_places_each_moved_character() {
    let tight = CharStyle { tsume: 50.0, ..style(12.0) };
    let runs =
        vec![run("H", style(12.0)), run("O", tight.clone()), run("H ", style(12.0)), run("OHO\nHO", CharStyle { tsume: 100.0, ..style(12.0) })];
    for justify in [Justify::Left, Justify::Center, Justify::Right] {
        assert_drawn_in_place(&area_doc(runs.clone(), 200.0, justify));
    }
    let d = area_doc(runs, 200.0, Justify::Left);
    let plain = tspans(&export(&area_doc(vec![run("HOH OHO\nHO", style(12.0))], 200.0, Justify::Left), &ExportOptions::default())).len();
    let fewer = tspans(&export(&d, &ExportOptions { fewer_tspans: true, ..Default::default() })).len();
    assert!(fewer > plain, "each moved character is placed with fewer tspans too: {plain} {fewer}");
    let mut t = TextObject::point(Point::ZERO, "", style(12.0));
    t.runs = vec![run("HO", tight)];
    let mut line = BezPath::new();
    line.move_to((20.0, 100.0));
    line.line_to((280.0, 100.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    let mut d = Document::new(300.0, 200.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
    assert!(!out.svg.contains("<textPath") && out.warnings.iter().any(|w| w.contains("Tsume")), "{:?}", out.warnings);
}

/// A 300 × 200 document with `runs` along a path.
fn path_doc(runs: Vec<TextRun>, path: &BezPath) -> Document {
    let mut t = TextObject::point(Point::ZERO, "", style(12.0));
    t.runs = runs;
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(path), start: 0.0, end: None };
    let mut d = Document::new(300.0, 200.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

fn level_path() -> BezPath {
    let mut line = BezPath::new();
    line.move_to((20.0, 100.0));
    line.line_to((280.0, 100.0));
    line
}

/// The baseline shift of each character of `t`.
fn shifts(t: &TextObject) -> Vec<(char, f64)> {
    t.runs.iter().flat_map(|r| r.text.chars().map(|c| (c, r.style.baseline_shift))).collect()
}

/// Baseline shift on a path is the `dy` of the run's `<tspan>`, undone by the next run that isn't
/// shifted, and it reads back as it was (#14171).
#[test]
fn baseline_shift_on_a_path_is_its_dy() {
    let up = |shift: f64| CharStyle { baseline_shift: shift, ..style(40.0) };
    for (first, second, dys) in [
        (0.0, 20.0, [None, Some(-20.0)]),
        (20.0, 0.0, [Some(-20.0), Some(20.0)]),
        (20.0, 20.0, [Some(-20.0), None]),
        (-5.0, 20.0, [Some(5.0), Some(-25.0)]),
    ] {
        // An empty run's shift moves nothing.
        let d = path_doc(vec![run("", up(7.0)), run("H", up(first)), run("x", up(second))], &level_path());
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        assert!(out.svg.contains("<textPath") && out.warnings.is_empty(), "{:?}: {}", out.warnings, out.svg);
        assert_eq!(tspans(&out.svg).iter().map(|t| attr(t, "dy")).collect::<Vec<_>>(), dys, "{}", out.svg);
        let back = vectorcraft_svg::import(&out.svg).unwrap();
        assert_eq!(shifts(&the_text(&back)), [('H', first), ('x', second)], "{}", out.svg);
    }
}

/// Each `dy` is rounded to the file's decimals, and the rounding doesn't add up: after many changes
/// of baseline shift, every character is still within half a step of its shift.
#[test]
fn rounded_baseline_shifts_do_not_drift() {
    let ramp: Vec<TextRun> =
        [0.0, 0.34, 0.68].iter().cycle().take(18).map(|&shift| run("H", CharStyle { baseline_shift: shift, ..style(12.0) })).collect();
    let opts = ExportOptions { decimals: 1, fewer_tspans: true, ..Default::default() };
    for (name, d) in [("path", path_doc(ramp.clone(), &level_path())), ("line", area_doc(ramp.clone(), 280.0, Justify::Left))] {
        let svg = export(&d, &opts);
        // The shift each character is drawn at, from the `dy` before it (fewer `<tspan>`s leave a
        // character that doesn't move in the text around it).
        let mut at = 0.0;
        let mut drawn = vec![];
        for piece in svg[svg.find("<text ").unwrap()..].split('<').skip(1) {
            let Some((tag, text)) = piece.split_once('>') else { continue };
            at -= attr(tag, "dy").unwrap_or(0.0);
            drawn.extend(text.chars().filter(|&c| c == 'H').map(|_| at));
        }
        assert_eq!(drawn.len(), ramp.len(), "{name}: {svg}");
        for (at, r) in drawn.iter().zip(&ramp) {
            assert!((at - r.style.baseline_shift).abs() < 0.051, "{name}: drawn at {at}, set to {}: {svg}", r.style.baseline_shift);
        }
    }
}

/// A `baseline-shift` in a file's `<textPath>` keeps its height over the path when the file is
/// saved again (#14171).
#[test]
fn an_imported_baseline_shift_on_a_path_is_saved() {
    let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="120" viewBox="0 0 300 120" font-size="40">
        <path id="p" d="M10 80H290" fill="none"/>
        <text><textPath href="#p">H<tspan baseline-shift="20">x</tspan></textPath></text></svg>"##;
    let texts = |d: &Document| {
        let mut out = vec![];
        d.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                out.push(shifts(t));
            }
        });
        out
    };
    let opened = vectorcraft_svg::import(source).unwrap();
    let svg = export(&opened, &ExportOptions::default());
    assert_eq!(tspans(&svg).iter().map(|t| attr(t, "dy")).collect::<Vec<_>>(), [None, Some(-20.0)], "{svg}");
    assert_eq!(texts(&vectorcraft_svg::import(&svg).unwrap()), [vec![('H', 0.0), ('x', 20.0)]], "{svg}");
}

/// A viewer moves shifted characters off a curved path as the canvas does: across the path where
/// each character sits.
#[test]
fn baseline_shift_on_a_curved_path_is_drawn_as_on_the_canvas() {
    let mut curve = BezPath::new();
    curve.move_to((20.0, 150.0));
    curve.curve_to((80.0, 40.0), (220.0, 40.0), (280.0, 150.0));
    let doc = |shift: f64| path_doc(vec![run("HOH", style(20.0)), run("OHO", CharStyle { baseline_shift: shift, ..style(20.0) })], &curve);
    // How far the shift moves each character, on the canvas and in a viewer.
    let moved = |plain: Vec<Drawn>, shifted: Vec<Drawn>| -> Vec<craft_geom::Vec2> {
        assert_eq!((plain.len(), shifted.len()), (6, 6));
        plain.iter().zip(&shifted).map(|(a, b)| b.1 - a.1).collect()
    };
    let (plain, faces) = canvas_glyph_positions(&doc(0.0));
    let canvas = moved(plain, canvas_glyph_positions(&doc(15.0)).0);
    let drawn = |shift: f64| viewer_glyph_positions(&export(&doc(shift), &ExportOptions::default()), &faces);
    let viewer = moved(drawn(0.0), drawn(15.0));
    for (i, (v, c)) in viewer.iter().zip(&canvas).enumerate() {
        assert!((*v - *c).hypot() < 0.25, "character {i}: the viewer moves it by {v:?}, the canvas by {c:?}");
        let shift = if i < 3 { 0.0 } else { 15.0 };
        assert!((v.hypot() - shift).abs() < 0.01, "character {i} moves by {v:?}");
    }
}

/// Reflected, scaled and skewed type on a path is drawn at its size and on its side of the path, shifted
/// characters too, and opens again as it was drawn. Type that is only moved or turned needs no
/// transform.
#[test]
fn transformed_type_on_a_path_is_drawn_as_on_the_canvas() {
    let doc = |xf: Affine| {
        let up = CharStyle { baseline_shift: 20.0, ..style(12.0) };
        let mut d = path_doc(vec![run("HO", style(12.0)), run("HO", up)], &level_path());
        let id = d.layers[0].children().unwrap()[0].id;
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            t.xf = xf;
        }
        d
    };
    for (name, xf, written) in [
        ("reflected", Affine::new([-1.0, 0.0, 0.0, 1.0, 300.0, 0.0]), Some("-1 0 0 1 300 0")),
        ("scaled", Affine::scale(0.5), Some("0.5 0 0 0.5 0 0")),
        ("stretched", Affine::scale_non_uniform(0.5, 1.5), Some("0.5 0 0 1.5 0 0")),
        ("skewed", Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0]), Some("1 0 0.5 1 0 0")),
        ("moved", Affine::translate((5.0, 8.0)), None),
    ] {
        let d = doc(xf);
        let svg = export(&d, &ExportOptions::default());
        assert!(svg.contains("<textPath"), "{name}: {svg}");
        let tag = &svg[svg.find("<text ").unwrap()..];
        let matrix = tag[..tag.find('>').unwrap()].split_once(" transform=\"matrix(").and_then(|(_, m)| m.split(')').next());
        assert_eq!(matrix, written, "{name}: {svg}");
        let (canvas, faces) = canvas_glyph_positions(&d);
        let back = vectorcraft_svg::import(&svg).unwrap();
        for (reader, drawn) in [("viewer", viewer_glyph_positions(&svg, &faces)), ("reopened", canvas_glyph_positions(&back).0)] {
            assert_eq!(drawn.len(), canvas.len(), "{name}, {reader}: {svg}");
            for ((s, v, vs), (_, c, cs)) in drawn.iter().zip(&canvas) {
                // A viewer may measure along the path less closely than across it.
                assert!((v.x - c.x).abs() < 1.0 && (v.y - c.y).abs() < 0.05, "{name}, {reader}: {s} at {v:?}, on the canvas at {c:?}: {svg}");
                assert!((vs / cs - 1.0).abs() < 0.002, "{name}, {reader}: {s} scaled by {vs}, on the canvas by {cs}: {svg}");
            }
        }
    }
}

/// Enlarged type on a path is as close to its place in a file with few decimals as other art: the
/// path, sizes, tracking and baseline shift, which the type's transform enlarges, take more of them.
#[test]
fn enlarged_type_on_a_path_keeps_its_precision() {
    let mut line = BezPath::new();
    line.move_to((1.04, 5.04));
    line.line_to((14.0, 5.04));
    let tracked = CharStyle { tracking: 40.0, ..style(1.04) };
    let mut d = path_doc(vec![run("H", tracked.clone()), run("O", CharStyle { baseline_shift: 0.04, ..tracked })], &line);
    let id = d.layers[0].children().unwrap()[0].id;
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        t.xf = Affine::scale(20.0);
    }
    let svg = export(&d, &ExportOptions { decimals: 1, ..Default::default() });
    let (canvas, faces) = canvas_glyph_positions(&d);
    let viewer = viewer_glyph_positions(&svg, &faces);
    assert_eq!((viewer.len(), canvas.len()), (2, 2), "{svg}");
    for ((s, v, vs), (_, c, cs)) in viewer.iter().zip(&canvas) {
        assert!((v.y - c.y).abs() < 0.11, "{s} at {v:?}, on the canvas at {c:?}: {svg}");
        assert!((vs / cs - 1.0).abs() < 0.002, "{s} scaled by {vs}, on the canvas by {cs}: {svg}");
    }
    // 40/1000 of 1.04 pt.
    assert!(svg.contains("letter-spacing=\"0.042\""), "{svg}");
}

/// A run whose characters a file can't hold carries no `dy`, which a reader would not take, so the
/// characters after it stay where they are drawn, on a path and on a line.
#[test]
fn a_run_without_written_characters_carries_no_shift() {
    let runs = vec![run("H", style(12.0)), run("\u{3}", CharStyle { baseline_shift: 20.0, ..style(12.0) }), run("O", style(12.0))];
    let opts = ExportOptions { fewer_tspans: true, ..Default::default() };
    for (name, d) in [("path", path_doc(runs.clone(), &level_path())), ("line", area_doc(runs, 200.0, Justify::Left))] {
        let svg = export(&d, &opts);
        assert!(svg.contains('H') && svg.contains('O') && !svg.contains(" dy="), "{name}: {svg}");
    }
}

/// The position after a tab, or at the start of a centered line, goes to the first run whose characters
/// the file has: a reader takes none from a run without any.
#[test]
fn a_run_without_written_characters_leaves_the_position_to_the_next() {
    // The start tag right before `text`.
    let tag = |svg: &str, text: &str| {
        let piece = svg.split("<tspan").skip(1).find(|p| p.split_once('>').is_some_and(|(_, t)| t.starts_with(text)));
        piece.and_then(|p| p.split_once('>')).map(|(tag, _)| tag.to_string()).unwrap_or_default()
    };
    // The "O" is back on the baseline after the shifted tab.
    let up = CharStyle { baseline_shift: 20.0, ..style(12.0) };
    let runs = vec![run("H\t", up), run("\u{3}", style(12.0)), run("O", style(12.0))];
    let svg = export(&area_doc(runs, 200.0, Justify::Left), &ExportOptions { fewer_tspans: true, ..Default::default() });
    let (line, after) = (tspans(&svg)[0], tag(&svg, "O"));
    assert!(attr(&after, "x").is_some_and(|x| x > 12.0), "{svg}");
    assert_eq!((attr(&after, "y"), attr(&after, "dy")), (attr(line, "y"), None), "{svg}");
    // Every line is centered, so each is placed once, at the frame's center.
    let runs = vec![run("H\n", style(12.0)), run("\u{3}", style(12.0)), run("O", style(12.0))];
    let svg = export(&area_doc(runs, 200.0, Justify::Center), &ExportOptions::default());
    let (first, second) = (tag(&svg, "H"), tag(&svg, "O"));
    assert!(attr(&second, "x").is_some_and(|x| (x - 100.0).abs() < 0.01), "{svg}");
    assert!((attr(&second, "y").unwrap() - attr(&first, "y").unwrap() - 14.4).abs() < 0.01, "{svg}");
}

/// Dynamic Text on a path scales the baseline shift with the type, and the file has the shift the
/// type is drawn at.
#[test]
fn dynamic_text_on_a_path_scales_its_baseline_shift() {
    let mut d = path_doc(vec![run("HO", style(12.0)), run("HO", CharStyle { baseline_shift: 4.0, ..style(12.0) })], &level_path());
    let id = d.layers[0].children().unwrap()[0].id;
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        t.dynamic_text = true;
    }
    let fit = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &the_text(&d)).fit_scale;
    assert!((fit - 1.0).abs() > 0.1, "the type is scaled to its path: {fit}");
    let svg = export(&d, &ExportOptions::default());
    let tags = tspans(&svg);
    assert_eq!(tags.len(), 2, "{svg}");
    assert_eq!(attr(tags[0], "dy"), None, "{svg}");
    assert!((attr(tags[1], "dy").unwrap() + 4.0 * fit).abs() < 0.01, "scaled by {fit}: {svg}");
}

/// Type on a path with a Character Rotation, or whose Horizontal and Vertical Scale differ, is
/// outlined with a warning that names the reason. Equal scales are the font size, and it stays text.
#[test]
fn rotated_and_unevenly_scaled_type_on_a_path_is_outlined() {
    let doc = |st: CharStyle| {
        let d = path_doc(vec![run("H", style(12.0)), run("O", st)], &level_path());
        vectorcraft_svg::export_full(&d, &ExportOptions::default(), None)
    };
    for (st, reason) in [
        (CharStyle { h_scale: 150.0, ..style(12.0) }, "Horizontal and Vertical Scale"),
        (CharStyle { v_scale: 150.0, ..style(12.0) }, "Horizontal and Vertical Scale"),
        (CharStyle { rotation: 30.0, ..style(12.0) }, "Character Rotation"),
    ] {
        let out = doc(st);
        assert!(!out.svg.contains("<textPath") && out.svg.contains("aria-label=\"HO\""), "{reason}: {}", out.svg);
        assert!(out.warnings.len() == 1 && out.warnings[0].contains(reason), "{reason}: {:?}", out.warnings);
    }
    let out = doc(CharStyle { h_scale: 150.0, v_scale: 150.0, ..style(12.0) });
    assert!(out.svg.contains("<textPath") && out.warnings.is_empty(), "{:?}: {}", out.warnings, out.svg);
    assert!(tspans(&out.svg)[1].contains("font-size=\"18\""), "{}", out.svg);
    // An empty run draws nothing, so its style outlines nothing.
    let empty = path_doc(vec![run("HO", style(12.0)), run("", CharStyle { h_scale: 150.0, rotation: 30.0, ..style(12.0) })], &level_path());
    let out = vectorcraft_svg::export_full(&empty, &ExportOptions::default(), None);
    assert!(out.svg.contains("<textPath") && out.warnings.is_empty(), "{:?}: {}", out.warnings, out.svg);
}

/// Proportional Metrics (#966) is written as the `palt` feature, beside the character's own.
#[test]
fn proportional_metrics_write_palt() {
    let proportional = CharStyle { proportional_metrics: true, ..style(12.0) };
    let both = CharStyle { proportional_metrics: true, features: vec!["dlig".into()], ..style(12.0) };
    let d = area_doc(vec![run("雅楽 ", style(12.0)), run("「あ」 ", proportional), run("ab", both)], 280.0, Justify::Left);
    let svg = export(&d, &ExportOptions::default());
    let tags = tspans(&svg);
    assert_eq!(tags.len(), 3, "{svg}");
    assert!(!tags[0].contains("palt"), "{}", tags[0]);
    assert!(tags[1].contains("font-feature-settings:&quot;palt&quot; 1"), "{}", tags[1]);
    assert!(tags[2].contains("dlig") && tags[2].contains("palt"), "{}", tags[2]);
}

/// A feature with a value (`salt=2`) is written as that value, `-tag` as 0, a plain tag as 1; a
/// tag whose value is not a number is left out.
#[test]
fn feature_values_write_their_number() {
    let valued = CharStyle { features: vec!["salt=2".into(), "-liga".into(), "ss01".into(), "swsh=12".into(), "salt=x".into()], ..style(12.0) };
    let d = area_doc(vec![run("ab ", style(12.0)), run("cd", valued)], 280.0, Justify::Left);
    let svg = export(&d, &ExportOptions::default());
    let tags = tspans(&svg);
    assert_eq!(tags.len(), 2, "{svg}");
    assert!(tags[1].contains("font-feature-settings:&quot;salt&quot; 2, &quot;liga&quot; 0, &quot;ss01&quot; 1, &quot;swsh&quot; 12"), "{}", tags[1]);
    assert!(!tags[1].contains("salt=x") && !tags[0].contains("salt"), "{svg}");
}

/// The SVG of one line of `text` in style `st`.
fn line_svg(text: &str, st: CharStyle) -> String {
    export(&area_doc(vec![run(text, st)], 280.0, Justify::Left), &ExportOptions::default())
}

/// 12 pt type in the Regular style of `family`, tracked by `tracking`.
fn tracked(family: &str, tracking: f64) -> CharStyle {
    CharStyle { font_family: family.into(), tracking, ..style(12.0) }
}

/// Type that sets nothing of its own is written without the settings the tests below look for.
#[test]
fn plain_type_writes_no_settings_of_its_own() {
    for svg in [line_svg("fi Own", style(12.0)), line_svg("Own", tracked("Inter", 0.0))] {
        assert!(svg.contains("<text"), "{svg}");
        for property in ["font-feature-settings", "font-optical-sizing", "font-variation-settings", "text-decoration", " dy="] {
            assert!(!svg.contains(property), "{property}: {svg}");
        }
    }
}

/// The layout draws All Caps with the font's capital forms (`case`), which a reader draws when asked.
#[test]
fn all_caps_write_their_capital_forms() {
    let svg = line_svg("Own", CharStyle { all_caps: true, ..style(12.0) });
    assert!(svg.contains("OWN") && svg.contains("font-feature-settings:&quot;case&quot; 1"), "{svg}");
}

/// The capital forms are also written for a font that has them as positions alone (`GPOS`), as one that
/// only raises its hyphens and parentheses.
#[test]
fn all_caps_write_capital_forms_a_font_only_positions() {
    // The pair kerning test font under a name of its own, its substitutions for capitals under a tag
    // that nothing asks for and its kerning as its capital forms.
    let mut font = vectorcraft_text::test_fonts::pair_kerning_font().unwrap();
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    let swaps = [(b"case".to_vec(), b"zzzz".to_vec()), (b"kern".to_vec(), b"case".to_vec()), (utf16("Pairtest"), utf16("Casetest"))];
    for (from, to) in &swaps {
        let found: Vec<usize> = (0..font.len()).filter(|&i| font[i..].starts_with(from)).collect();
        assert!(!found.is_empty(), "{from:?}");
        for at in found {
            font[at..at + to.len()].copy_from_slice(to);
        }
    }
    let db = vectorcraft_text::FontDb::global();
    assert_eq!(db.add_font(font), 1);
    let st = tracked("Casetest Sans", 0.0);
    let face = db.style_face(&st).unwrap();
    assert!(!face.has_substitution_feature(*b"case") && face.has_positioning_feature(*b"case"));
    let svg = line_svg("a-b", CharStyle { all_caps: true, ..st });
    assert!(svg.contains("font-feature-settings:&quot;case&quot; 1"), "{svg}");
}

/// A reader leaves the ligatures and contextual alternates out of letter-spaced type, and the layout
/// leaves out ligatures alone, from a tracking of its own. The file says which are drawn where the
/// two differ.
#[test]
fn letter_spaced_type_writes_the_ligatures_it_is_drawn_with() {
    const SERIF: &str = "Source Serif 4";
    // Drawn as a ligature and as letters, as a reader draws them.
    for tracking in [0.0, 100.0] {
        let svg = line_svg("fi", tracked(SERIF, tracking));
        assert!(svg.contains("<text") && !svg.contains("font-feature-settings"), "{tracking}: {svg}");
    }
    let svg = line_svg("fi", tracked(SERIF, 20.0));
    assert!(svg.contains("font-feature-settings:&quot;liga&quot; 1"), "drawn as a ligature: {svg}");
    // Tracking that the kerning takes back is no letter spacing, and still keeps the letters apart.
    let svg = line_svg("fi", CharStyle { kerning: Some(-100.0), ..tracked(SERIF, 100.0) });
    assert!(svg.contains("font-feature-settings:&quot;liga&quot; 0"), "{svg}");
    let svg = line_svg("fi", tracked("Inter", 100.0));
    assert!(svg.contains("font-feature-settings:&quot;calt&quot; 1"), "{svg}");
    // A setting of the style's own that says the same is written once.
    let svg = line_svg("fi", CharStyle { features: vec!["liga".into()], ..tracked(SERIF, 20.0) });
    assert_eq!(svg.matches("liga").count(), 1, "{svg}");
}

/// Live text preserves separate letters from the source layout, also where a Character Direction that a Standard
/// composer doesn't use is left out of it.
#[test]
fn source_layout_keeps_letters_apart_in_live_text() {
    use vectorcraft_doc::{Composer, ParaDirection};
    for (composer, direction) in [(Composer::default(), None), (Composer::StandardEveryLine, Some(ParaDirection::RightToLeft))] {
        let st = CharStyle { features: vec!["liga".into(), "dlig".into()], char_direction: direction, ..tracked("Source Serif 4", 0.0) };
        let mut t = TextObject::point(Point::new(20.0, 50.0), "fi", st);
        t.para.composer = composer;
        let db = vectorcraft_text::FontDb::global();
        assert_eq!(vectorcraft_text::layout(db, &t).glyphs.len(), 1, "{composer:?}");
        t.keep_source_spacing(None, true);

        let mut doc = Document::new(300.0, 200.0);
        let node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let svg = export(&doc, &ExportOptions::default());
        assert!(svg.contains("<text"), "{composer:?}: {svg}");
        for tag in ["liga", "clig", "dlig"] {
            assert!(svg.contains(&format!("&quot;{tag}&quot; 0")), "{composer:?}: {svg}");
            assert!(!svg.contains(&format!("&quot;{tag}&quot; 1")), "{composer:?}: {svg}");
        }
        let opened = the_text(&vectorcraft_svg::import(&svg).unwrap());
        assert_eq!(opened.plain_text(), "fi", "{composer:?}");
        assert_eq!(vectorcraft_text::layout(db, &opened).glyphs.len(), 2, "{composer:?}: {svg}");
    }
}

/// Source spacing that a Character Direction put out of use stays unused in live text, where a Standard composer
/// leaves that direction out: the letters that the layout joins stay joined.
#[test]
fn source_layout_out_of_use_keeps_no_letters_apart_in_live_text() {
    let glyphs = |t: &TextObject| vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).glyphs.len();
    let st = CharStyle { features: vec!["liga".into(), "dlig".into()], ..tracked("Source Serif 4", 0.0) };
    let doc = with_type(area_doc(vec![run("fi", st)], 280.0, Justify::Left), |t| {
        t.para.composer = vectorcraft_doc::Composer::StandardEveryLine;
        t.keep_source_spacing(None, true);
        assert_eq!(glyphs(t), 2);
        t.runs[0].style.char_direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
        assert_eq!(glyphs(t), 1, "the spacing is out of use");
    });
    let svg = export(&doc, &ExportOptions::default());
    assert!(svg.contains("<text") && !svg.contains("&quot;liga&quot; 0"), "{svg}");
    assert_eq!(glyphs(&the_text(&vectorcraft_svg::import(&svg).unwrap())), 1, "{svg}");
}

/// Type in a font with contextual ligatures (`clig`) and no standard ones opens with the ligatures it
/// was saved with. In a font that also has standard ones, a setting for `clig` alone leaves those.
#[test]
fn contextual_ligatures_open_as_they_were_saved() {
    // The optical size test font under a name of its own, with its ligatures as contextual ones.
    let mut font = vectorcraft_text::test_fonts::optical_size_font().unwrap();
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    for (from, to) in [(b"liga".to_vec(), b"clig".to_vec()), (utf16("Opsztest"), utf16("Kligtest"))] {
        let found: Vec<usize> = (0..font.len()).filter(|&i| font[i..].starts_with(&from)).collect();
        assert!(!found.is_empty(), "{from:?}");
        for at in found {
            font[at..at + to.len()].copy_from_slice(&to);
        }
    }
    let db = vectorcraft_text::FontDb::global();
    assert!(db.add_font(font) > 0);
    let family = "Kligtest Sans";
    let face = db.style_face(&tracked(family, 0.0)).unwrap();
    assert!(face.has_substitution_feature(*b"clig") && !face.has_substitution_feature(*b"liga"));
    let opened = |svg: &str| the_text(&vectorcraft_svg::import(svg).unwrap()).runs[0].style.clone();
    // The kerning takes the tracking back, and the other way around: the letter spacing alone doesn't say
    // whether the type has ligatures.
    for (tracking, kerning, written, features) in [(100.0, -100.0, "clig&quot; 0", ["-liga"]), (0.0, 100.0, "clig&quot; 1", ["liga"])] {
        let svg = line_svg("fi", CharStyle { kerning: Some(kerning), ..tracked(family, tracking) });
        assert!(svg.contains(written) && !svg.contains("liga"), "{svg}");
        assert_eq!(opened(&svg).features, features, "{svg}");
    }
    let with = |family: &str, style: &str| {
        opened(&format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200"><text x="20" y="20" font-size="12" font-family="{family}" style="{style}">fi</text></svg>"#
        ))
    };
    for (style, features) in [("font-feature-settings: 'clig' 0", "-liga"), ("letter-spacing: 3px; font-feature-settings: 'clig'", "liga")] {
        assert_eq!(with(family, style).features, [features], "{style}");
        assert!(with("Source Sans 3", style).features.is_empty(), "{style}");
        // A setting for the standard ligatures, which the font doesn't have, changes nothing.
        assert_eq!(with(family, &format!("{style}, 'liga' {}", u8::from(features == "-liga"))).features, [features], "{style}");
    }
}

/// Type in a font with an optical size axis is drawn at the font's default optical size, or at the
/// one its named instance or the style sets, and the file asks for that one.
#[test]
fn the_optical_size_type_is_drawn_at_is_written() {
    use vectorcraft_text::test_fonts::{OPTICAL_SIZE_FAMILY, optical_size_font};
    vectorcraft_text::FontDb::global().add_font(optical_size_font().unwrap());
    let written = |st: CharStyle| {
        let svg = line_svg("Own", st);
        (svg.contains("font-optical-sizing:none"), svg.matches("opsz").count(), svg)
    };
    let regular = tracked(OPTICAL_SIZE_FAMILY, 0.0);
    // The style's own size is no setting of the type once the file is open, and neither is the font size.
    let settings = |svg: &str| the_text(&vectorcraft_svg::import(svg).unwrap()).runs[0].style.font_axes.clone();
    let (off, sizes, svg) = written(CharStyle { size: 40.0, ..regular.clone() });
    assert_eq!((off, sizes), (true, 0), "{svg}");
    assert!(settings(&svg).is_empty(), "{:?}", settings(&svg));
    let (off, sizes, svg) = written(CharStyle { font_style: "10pt Bold".into(), ..regular.clone() });
    assert_eq!((off, sizes), (true, 1), "{svg}");
    assert!(svg.contains("&quot;opsz&quot; 10"), "{svg}");
    assert!(settings(&svg).is_empty(), "{:?}", settings(&svg));
    let variable = svg.replace("font-optical-sizing:none", "font-optical-sizing:var(--o, none)");
    assert!(variable != svg && settings(&variable).is_empty(), "{:?}", settings(&variable));
    // One set on the type stays a setting, also when it is the size the style has.
    for (font_style, size) in [("Regular", 20.0), ("Regular", 12.0), ("10pt Bold", 10.0)] {
        let st = CharStyle { font_style: font_style.into(), font_axes: [("opsz".to_string(), size)].into(), ..regular.clone() };
        let (off, sizes, svg) = written(st);
        assert_eq!((off, sizes), (false, 1), "{svg}");
        assert!(svg.contains(&format!("&quot;opsz&quot; {size}")), "{svg}");
        assert_eq!(settings(&svg).get("opsz"), Some(&size), "{font_style}: {svg}");
    }
}

/// An underline is drawn through the letters that cross it, and the file asks for that beside the
/// underline alone.
#[test]
fn underlined_type_writes_an_unbroken_line() {
    for (underline, strikethrough) in [(true, false), (true, true), (false, true)] {
        let svg = line_svg("gypsy", CharStyle { underline, strikethrough, ..style(12.0) });
        assert!(svg.contains("text-decoration="), "{svg}");
        assert_eq!(svg.contains("text-decoration-skip-ink:none"), underline, "{svg}");
    }
    // The `<text>` around the runs has neither, so the runs that aren't underlined don't either.
    let runs = vec![run("gyp", CharStyle { underline: true, ..style(12.0) }), run("sy", style(12.0))];
    let svg = export(&area_doc(runs, 280.0, Justify::Left), &ExportOptions::default());
    let tags = tspans(&svg);
    assert_eq!(tags.len(), 2, "{svg}");
    assert!(tags[0].contains("skip-ink") && !tags[1].contains("skip-ink") && svg.matches("skip-ink").count() == 1, "{svg}");
}

/// The length in ems that the CSS in `tag` gives `property` as a percentage (`5%`, or
/// `max(5%, 0.5px)`).
fn ems(tag: &str, property: &str) -> Option<f64> {
    let (_, value) = tag.split_once(&format!("{property}:"))?;
    let (percent, _) = value.strip_prefix("max(").unwrap_or(value).split_once('%')?;
    percent.parse::<f64>().ok().map(|v| v / 100.0)
}

/// Asserts that the SVG of `d`, a line of underlined runs, gives each run the underline that the
/// canvas draws: as thick, and as far below the baseline.
#[track_caller]
fn assert_underlines_written(name: &str, d: &Document) {
    let t = the_text(d);
    let db = vectorcraft_text::FontDb::global();
    let lay = vectorcraft_text::layout(db, &t);
    let bars = vectorcraft_text::decorations(&lay, db, &t);
    let svg = export(d, &ExportOptions::default());
    let tags: Vec<&str> = tspans(&svg).into_iter().filter(|tag| tag.contains("underline")).collect();
    assert!(!bars.is_empty() && tags.len() == bars.len(), "{name}: {} bars: {svg}", bars.len());
    for ((run, bar), tag) in bars.iter().zip(tags) {
        let bar = craft_geom::kurbo::Shape::bounding_box(bar);
        let first = lay.glyphs.iter().find(|g| g.run == *run).unwrap();
        let st = &t.runs[*run].style;
        let em = st.size * st.v_scale / 100.0;
        let points = |property: &str| em * ems(tag, property).unwrap_or_else(|| panic!("{name}, {property}: {svg}"));
        let written = [points("text-decoration-thickness"), points("text-underline-offset")];
        let drawn = [bar.height(), bar.y0 - (first.xf * Point::ZERO).y];
        assert!(written.iter().zip(drawn).all(|(a, b)| (a - b).abs() < 1e-4), "{name}: {written:?} for {drawn:?}: {svg}");
    }
    let back = the_text(&vectorcraft_svg::import(&svg).unwrap());
    assert!(back.runs.iter().any(|r| r.style.underline), "{name}: {svg}");
}

/// A reader draws an underline by its own choice of thickness and place unless the file gives them,
/// as shares of the run's height, which its Vertical Scale is part of.
#[test]
fn underlined_type_writes_the_thickness_and_place_of_its_line() {
    let lined = |st: CharStyle| CharStyle { underline: true, ..st };
    for (name, runs) in [
        ("plain", vec![run("gypsy", lined(style(12.0)))]),
        ("scaled", vec![run("gypsy", lined(CharStyle { h_scale: 150.0, v_scale: 80.0, ..style(20.0) }))]),
        ("raised", vec![run("gypsy", lined(CharStyle { baseline_shift: 4.0, ..style(20.0) }))]),
        ("two sizes and fonts", vec![run("Own ", lined(style(24.0))), run("gypsy", lined(tracked("Inter", 0.0)))]),
    ] {
        assert_underlines_written(name, &area_doc(runs, 280.0, Justify::Left));
    }
    let hebrew = bidi_doc("\u{5D0}\u{5D1}\u{5D2} abc", |t| t.runs[0].style.underline = true);
    assert!(text_tag(&export(&hebrew, &ExportOptions::default())).contains(" direction=\"rtl\""));
    assert_underlines_written("right to left", &hebrew);
}

#[test]
fn turned_characters_with_decorations_are_outlined() {
    for (underline, strikethrough) in [(true, false), (false, true), (true, true)] {
        let st = CharStyle { rotation: 30.0, underline, strikethrough, ..style(20.0) };
        let d = area_doc(vec![run("gypsy", st)], 280.0, Justify::Left);
        for fewer_tspans in [false, true] {
            let out = vectorcraft_svg::export_full(&d, &ExportOptions { fewer_tspans, ..Default::default() }, None);
            assert!(!out.svg.contains("<text") && !out.svg.contains("text-decoration"), "{}", out.svg);
            assert!(out.svg.contains("<path") && out.svg.contains("aria-label=\"gypsy\""), "{}", out.svg);
            assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
            assert!(out.warnings[0].contains("preserve straight bars"), "{:?}", out.warnings);
        }
    }
}

/// Every styling writes the lines' thickness and place as CSS, which SVG has no attributes for. SVG
/// Tiny 1.2 has no CSS: they are left out, with a warning.
#[test]
fn the_thickness_and_place_of_lines_are_css() {
    use vectorcraft_svg::{Profile, Styling, export_full};
    let d = area_doc(vec![run("gypsy", CharStyle { underline: true, ..style(12.0) })], 280.0, Justify::Left);
    for styling in [Styling::PresentationAttributes, Styling::InlineStyle, Styling::StyleEntities, Styling::InternalCss] {
        // An entity's value has `%` as a reference.
        let svg = export(&d, &ExportOptions { styling, ..Default::default() }).replace("&#37;", "%");
        for property in ["text-decoration-thickness", "text-underline-offset"] {
            assert_eq!(ems(&svg, property), Some(0.05), "{styling:?}, {property}: {svg}");
            assert!(!svg.contains(&format!(" {property}=")), "{styling:?}, {property}: {svg}");
        }
    }
    let tiny = export_full(&d, &ExportOptions { profile: Profile::Tiny12, ..Default::default() }, None);
    let svg = &tiny.svg;
    assert!(svg.contains("text-decoration=\"underline\"") && !svg.contains("thickness") && !svg.contains("underline-offset"), "{svg}");
    assert!(tiny.warnings.iter().any(|w| w.contains("thickness and place of underlines")), "{:?}", tiny.warnings);
}

/// One thickness goes for every line of a style: where the font's underline and strikethrough differ
/// in thickness, type with both leaves it to the reader. A strikethrough has no place to give.
#[test]
fn a_thickness_is_written_where_it_is_that_of_every_line() {
    const FAMILY: &str = "SVGUnequalLines";
    let mut font = vectorcraft_text::test_fonts::named_copy(false, (FAMILY, "Regular", "1.0", FAMILY)).unwrap();
    // Twice the thickness of the strikethrough (`yStrikeoutSize` in the font's OS/2 table).
    let table = font[12..].chunks(16).find(|r| r.starts_with(b"OS/2")).map(|r| u32::from_be_bytes([r[8], r[9], r[10], r[11]]) as usize).unwrap();
    font[table + 26..table + 28].copy_from_slice(&100u16.to_be_bytes());
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
    for (family, underline, strikethrough, thickness) in [
        ("Source Sans 3", true, true, Some(0.05)),
        ("Source Sans 3", false, true, Some(0.05)),
        (FAMILY, true, false, Some(0.05)),
        (FAMILY, false, true, Some(0.1)),
        (FAMILY, true, true, None),
    ] {
        let svg = line_svg("Own", CharStyle { underline, strikethrough, ..tracked(family, 0.0) });
        let written = (ems(&svg, "text-decoration-thickness"), ems(&svg, "text-underline-offset"));
        assert_eq!(written, (thickness, underline.then_some(0.05)), "{family}, {underline}, {strikethrough}: {svg}");
    }
}

/// A file whose lines have another thickness and place opens with the lines, drawn as the font's.
#[test]
fn a_file_with_lines_of_its_own_thickness_opens() {
    let style = "text-decoration:underline;text-decoration-thickness:3px;text-underline-offset:9px";
    let text = format!("<text x=\"5\" y=\"30\" style=\"{style}\">Own</text>");
    let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"50\">{text}</svg>");
    let t = the_text(&vectorcraft_svg::import(&svg).unwrap());
    assert!(t.runs[0].style.underline && !t.runs[0].style.strikethrough, "{:?}", t.runs[0].style);
}

/// Smaller characters that Character Alignment moves off the baseline are written where they are
/// drawn: at a `y` of their own where each run is placed, and with a `dy`, their baseline shift
/// included, in a line that is placed once.
#[test]
fn character_alignment_moves_smaller_characters_in_every_line() {
    let small = CharStyle { char_align: vectorcraft_doc::CharAlign::EmBoxCenter, baseline_shift: 3.0, ..style(12.0) };
    let runs = || vec![run("A", style(24.0)), run("b", small.clone()), run("C", style(24.0))];
    for (name, justify, fewer_tspans) in [("placed", Justify::Left, false), ("anchored", Justify::Center, false), ("fewer", Justify::Left, true)] {
        let d = area_doc(runs(), 200.0, justify);
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &the_text(&d));
        assert_eq!(lay.glyphs.len(), 3, "{name}");
        let [a, b, c] = [0, 1, 2].map(|i| lay.glyphs[i].origin.y);
        assert!((b - a).abs() > 1.0 && (c - a).abs() < 1e-9, "{name}: the small character is off the baseline: {a}, {b}");
        let svg = export(&d, &ExportOptions { fewer_tspans, ..Default::default() });
        let shifts: Vec<f64> = tspans(&svg).iter().filter_map(|tag| attr(tag, "dy")).collect();
        let expected = if name == "placed" { vec![-3.0] } else { vec![b - a - 3.0, a - b + 3.0] };
        assert_eq!(shifts.len(), expected.len(), "{name}: {svg}");
        assert!(shifts.iter().zip(&expected).all(|(at, to)| (at - to).abs() < 0.02), "{name}: {shifts:?} for {expected:?}: {svg}");
    }
}

/// The hyphen where a line breaks stands on the baseline, beside smaller characters that Character
/// Alignment moves off it, and the file writes it there.
#[test]
fn a_line_break_hyphen_stays_on_the_baseline_beside_aligned_characters() {
    let small = CharStyle { char_align: vectorcraft_doc::CharAlign::EmBoxCenter, ..style(12.0) };
    let d = area_doc(vec![run("A ", style(24.0)), run("hyphen\u{ad}ation", small)], 70.0, Justify::Left);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &the_text(&d));
    assert_eq!(lay.lines.len(), 2, "the word breaks once");
    let svg = export(&d, &ExportOptions { fewer_tspans: true, ..Default::default() });
    let pieces: Vec<(&str, &str)> = svg.split("<tspan").skip(1).filter_map(|p| p.split_once('>')).collect();
    let shift = |text: &str| pieces.iter().find(|(_, t)| t.starts_with(text)).and_then(|(tag, _)| attr(tag, "dy"));
    let moved = shift("hyphen<").unwrap_or_else(|| panic!("the word is moved: {svg}"));
    assert!(moved.abs() > 1.0, "{svg}");
    assert_eq!(shift("-<"), Some(-moved), "{svg}");
}

/// The underline of a run whose characters stand at two heights is one straight line on the canvas,
/// and each piece of the run in the file gives it at the same height.
#[test]
fn the_underline_of_a_run_at_two_heights_is_one_line() {
    let small = CharStyle { char_align: vectorcraft_doc::CharAlign::EmBoxCenter, underline: true, ..style(12.0) };
    let svg = export(&area_doc(vec![run("A ", style(24.0)), run("hyphen\u{ad}ation", small)], 70.0, Justify::Left), &ExportOptions::default());
    let pieces: Vec<(&str, &str)> = svg.split("<tspan").skip(1).filter_map(|p| p.split_once('>')).collect();
    let place = |text: &str| {
        let (tag, _) = pieces.iter().find(|(_, t)| t.starts_with(text)).unwrap_or_else(|| panic!("{text}: {svg}"));
        let y = attr(tag, "y").unwrap_or_else(|| panic!("{text} is placed: {svg}"));
        (y, y + 12.0 * ems(tag, "text-underline-offset").unwrap_or_else(|| panic!("{text} is underlined: {svg}")))
    };
    let ((word, line), (hyphen, beside)) = (place("hyphen<"), place("-<"));
    assert!((word - hyphen).abs() > 1.0, "the word is off the hyphen's baseline: {svg}");
    assert!((line - beside).abs() < 0.02, "{line} and {beside}: {svg}");
}

/// The font features a file has open as the settings they were written from.
#[test]
fn font_features_open_as_the_settings_they_were_written_from() {
    use vectorcraft_doc::GlyphForm;
    const SERIF: &str = "Source Serif 4";
    let listed = |tag: &str, tracking: f64| CharStyle { features: vec![tag.into()], ..tracked(SERIF, tracking) };
    for (name, st) in [
        ("All Caps", CharStyle { all_caps: true, ..style(12.0) }),
        ("Proportional Metrics", CharStyle { proportional_metrics: true, ..style(12.0) }),
        ("a glyph form", CharStyle { glyph_form: GlyphForm::Jis78, ..style(12.0) }),
        ("no ligatures", listed("-liga", 0.0)),
        ("ligatures in widely spaced type", listed("liga", 100.0)),
        ("a drawn ligature in letter-spaced type", tracked(SERIF, 20.0)),
        ("no contextual alternates", CharStyle { features: vec!["-calt".into()], ..tracked("Inter", 0.0) }),
        ("contextual alternates in letter-spaced type", tracked("Inter", 100.0)),
        ("discretionary ligatures", listed("dlig", 0.0)),
        ("an alternate by number", listed("salt=2", 0.0)),
    ] {
        let svg = line_svg("OFFICE", st.clone());
        assert!(svg.contains("font-feature-settings"), "{name}: {svg}");
        let back = the_text(&vectorcraft_svg::import(&svg).unwrap()).runs.remove(0);
        assert_eq!(back.text, "OFFICE", "{name}");
        let settings = |st: &CharStyle| (st.all_caps, st.proportional_metrics, st.glyph_form, st.features.clone());
        assert_eq!(settings(&back.style), settings(&st), "{name}: {svg}");
        assert!((back.style.tracking - st.tracking).abs() < 0.1, "{name}: {}", back.style.tracking);
    }
}

/// The ligature setting of a font that has its ligatures under `clig` alone is written as `clig`, and
/// opens as the ligature setting of the type. Another font keeps its own ligatures without it.
#[test]
fn the_ligature_setting_of_a_font_with_only_clig_opens_again() {
    // The pair kerning test font under a name of its own, its ligatures under `clig`.
    let mut font = vectorcraft_text::test_fonts::pair_kerning_font().unwrap();
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    for (from, to) in [(b"liga".to_vec(), b"clig".to_vec()), (utf16("Pairtest"), utf16("Cligtest"))] {
        while let Some(at) = font.windows(from.len()).position(|w| w == from) {
            font[at..at + to.len()].copy_from_slice(&to);
        }
    }
    let db = vectorcraft_text::FontDb::global();
    assert_eq!(db.add_font(font), 1);
    let face = db.style_face(&tracked("Cligtest Sans", 0.0)).unwrap();
    assert!(face.has_substitution_feature(*b"clig") && !face.has_substitution_feature(*b"liga"));

    let features = |svg: &str| the_text(&vectorcraft_svg::import(svg).unwrap()).runs[0].style.features.join(" ");
    // Tracking and manual kerning open as one letter spacing.
    for (tracking, kerning, clig, opened) in [(20.0, None, 1, ""), (0.0, Some(100.0), 1, "liga"), (100.0, Some(-100.0), 0, "-liga")] {
        let svg = line_svg("fi", CharStyle { kerning, ..tracked("Cligtest Sans", tracking) });
        assert!(svg.contains(&format!("font-feature-settings:&quot;clig&quot; {clig}")), "{tracking} {kerning:?}: {svg}");
        assert_eq!(features(&svg), opened, "{tracking} {kerning:?}: {svg}");
    }
    for (family, settings, opened) in [
        ("Cligtest Sans", "'clig' 0", "-liga"),
        ("Cligtest Sans", "'clig' 0, 'liga' 0", "-liga"),
        ("Cligtest Sans", "'clig' 0, 'liga' 1", "-liga"),
        ("Cligtest Sans", "'clig' 1, 'liga' 0", ""),
        ("Source Serif 4", "'clig' 0", ""),
        ("Source Serif 4", "'clig' 0, 'liga' 1", ""),
        ("Source Serif 4", "'clig' 1, 'liga' 0", "-liga"),
        // Without the font, `liga` alone decides.
        ("Missingclig Sans", "'clig' 0", ""),
        ("Missingclig Sans", "'clig' 1, 'liga' 0", "-liga"),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><text y="20" style="font-family: '{family}'; font-feature-settings: {settings}">fi</text></svg>"#
        );
        assert_eq!(features(&svg), opened, "{family}: {settings}");
    }
}

/// Identically styled runs retain their own language, even when SVG export uses fewer spans.
#[test]
fn live_text_keeps_run_languages() {
    let tagged = [("ગુજરાતી ", "gu"), ("हिन्दी ", "hi"), ("English ", "en-GB"), ("other ", "x-unknown")];
    let mut runs: Vec<_> = tagged.iter().map(|&(text, language)| run(text, CharStyle { language: Some(language.into()), ..style(12.0) })).collect();
    runs.push(run("default", style(12.0)));
    let plain: String = runs.iter().map(|r| r.text.as_str()).collect();

    let area = area_doc(runs.clone(), 280.0, Justify::Left);
    let mut path = BezPath::new();
    path.move_to((20.0, 100.0));
    path.line_to((280.0, 100.0));
    let mut text = TextObject::point(Point::ZERO, "", style(12.0));
    text.runs = runs;
    text.kind = TextKind::OnPath { path: PathData::from_bezpath(&path), start: 0.0, end: None };
    let mut on_path = Document::new(300.0, 200.0);
    let node = Node::new(on_path.alloc_id(), NodeKind::Text(Box::new(text)));
    on_path.insert(Some(on_path.layers[0].id), 0, node).unwrap();

    for (doc, on_path) in [(&area, false), (&on_path, true)] {
        for fewer_tspans in [false, true] {
            let svg = export(doc, &ExportOptions { fewer_tspans, ..Default::default() });
            let xml = usvg::roxmltree::Document::parse(&svg).unwrap();
            let text = xml.descendants().find(|n| n.has_tag_name(if on_path { "textPath" } else { "text" })).unwrap();
            let mut contents = String::new();
            let mut languages = Vec::new();
            for node in text.descendants().filter(|n| n.is_text()) {
                let value = node.text().unwrap();
                contents.push_str(value);
                if let Some(tag) = node.ancestors().find_map(|n| n.attribute(("http://www.w3.org/XML/1998/namespace", "lang"))) {
                    languages.push((value, tag));
                }
            }
            assert_eq!(contents, plain, "{svg}");
            assert_eq!(languages, tagged, "{svg}");
        }
    }
}

/// Runs keep their languages when their SVG is opened again, in area type and on a path, also a
/// language the list lacks; a run in the default language stays without one.
#[test]
fn run_languages_read_back() {
    let languages = [("Grün ", Some("de")), ("colour ", Some("en-GB")), ("other ", Some("x-unknown")), ("default", None)];
    let runs: Vec<_> = languages.iter().map(|&(text, l)| run(text, CharStyle { language: l.map(Into::into), ..style(12.0) })).collect();
    let area = area_doc(runs.clone(), 280.0, Justify::Left);
    let mut line = BezPath::new();
    line.move_to((20.0, 100.0));
    line.line_to((280.0, 100.0));
    let mut text = TextObject::point(Point::ZERO, "", style(12.0));
    text.runs = runs;
    text.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    let mut on_path = Document::new(300.0, 200.0);
    let node = Node::new(on_path.alloc_id(), NodeKind::Text(Box::new(text)));
    on_path.insert(Some(on_path.layers[0].id), 0, node).unwrap();

    for (name, doc) in [("area", &area), ("path", &on_path)] {
        for fewer_tspans in [false, true] {
            let svg = export(doc, &ExportOptions { fewer_tspans, ..Default::default() });
            let back = the_text(&vectorcraft_svg::import(&svg).unwrap_or_else(|e| panic!("{name}: {e}\n{svg}")));
            for (part, language) in languages {
                let read = back.runs.iter().find(|r| r.text.contains(part.trim())).map(|r| r.style.language.as_deref());
                assert_eq!(read, Some(language), "{name}, fewer tspans {fewer_tspans}, {part}: {:?}\n{svg}", back.runs);
            }
        }
    }
}

/// Character Direction: live text writes each run set Left to Right or Right to Left as a bidi
/// embedding (`direction` and `unicode-bidi`).
#[test]
fn character_direction_is_written_on_its_runs() {
    use vectorcraft_doc::ParaDirection;
    let ltr = CharStyle { char_direction: Some(ParaDirection::LeftToRight), ..style(12.0) };
    let d = area_doc(vec![run("Due ", style(12.0)), run("21 10 2026", ltr.clone()), run(" ok", style(12.0))], 280.0, Justify::Left);
    let svg = export(&d, &ExportOptions::default());
    let tags = tspans(&svg);
    assert_eq!(tags.len(), 3, "{svg}");
    assert!(!tags[0].contains("direction") && !tags[2].contains("direction"), "{svg}");
    assert!(tags[1].contains(" direction=\"ltr\" unicode-bidi=\"embed\""), "{}", tags[1]);
    // Type on a path: on the run's `<tspan>` in the `<textPath>` too.
    let mut on_path = TextObject::point(Point::ZERO, "", style(12.0));
    on_path.runs = vec![run("Due ", style(12.0)), run("21 10 2026", ltr)];
    let mut line = BezPath::new();
    line.move_to((20.0, 100.0));
    line.line_to((280.0, 100.0));
    on_path.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    let mut d = Document::new(300.0, 200.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(on_path)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let svg = export(&d, &ExportOptions::default());
    let tags = tspans(&svg);
    assert!(svg.contains("<textPath") && tags.len() == 2, "{svg}");
    assert!(!tags[0].contains("direction") && tags[1].contains(" direction=\"ltr\" unicode-bidi=\"embed\""), "{svg}");
    // A run set Right to Left, nested in its line's `<tspan>`, also when its characters are drawn
    // left to right (digits inside an embedding stay left to right).
    let rtl = CharStyle { char_direction: Some(ParaDirection::RightToLeft), ..style(12.0) };
    for date in ["21 10 2026", "2026"] {
        let d = area_doc(vec![run("Due ", style(12.0)), run(date, rtl.clone())], 280.0, Justify::Left);
        let svg = export(&d, &ExportOptions::default());
        let tags = tspans(&svg);
        assert_eq!(tags.len(), 3, "{date}: {svg}");
        assert!(attr(tags[0], "x").is_some() && !tags[1].contains("direction"), "{date}: {svg}");
        assert!(tags[2].contains(" direction=\"rtl\" unicode-bidi=\"embed\"") && attr(tags[2], "x").is_none(), "{date}: {svg}");
        assert_reads_back(&d, &svg);
    }
}

/// The one type object of `d`.
fn only_text(d: &Document) -> TextObject {
    let mut texts = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            texts.push((**t).clone());
        }
    });
    assert_eq!(texts.len(), 1);
    texts.remove(0)
}

/// `svg` opens as one type object with the characters, runs' directions and places of the type of `d`.
#[track_caller]
fn assert_reads_back(d: &Document, svg: &str) {
    let (was, now) = (only_text(d), only_text(&vectorcraft_svg::import(svg).unwrap()));
    assert_eq!(now.plain_text(), was.plain_text(), "{svg}");
    let directions = |t: &TextObject| t.runs.iter().map(|r| r.style.char_direction).collect::<Vec<_>>();
    assert_eq!(directions(&now), directions(&was), "{svg}");
    let places = |t: &TextObject| {
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        lay.glyphs.iter().map(|g| (g.byte, g.rtl, t.xf * g.origin)).collect::<Vec<_>>()
    };
    let (was, now) = (places(&was), places(&now));
    assert_eq!(now.len(), was.len(), "{svg}");
    for (a, b) in was.iter().zip(&now) {
        assert!((a.0, a.1) == (b.0, b.1) && (a.2 - b.2).hypot() < 0.02, "{a:?} {b:?}: {svg}");
    }
}

/// Point type `text` at (150, 50) in a 300 × 200 document, changed by `edit`.
fn bidi_doc(text: &str, edit: impl FnOnce(&mut TextObject)) -> Document {
    let mut t = TextObject::point(Point::new(150.0, 50.0), text, style(12.0));
    edit(&mut t);
    let mut d = Document::new(300.0, 200.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// The start tag of the `<text>` of `svg`.
fn text_tag(svg: &str) -> &str {
    let from = svg.find("<text").unwrap_or_else(|| panic!("no live text: {svg}"));
    &svg[from..from + svg[from..].find('>').unwrap()]
}

/// Right-to-left type is live text in logical order with its base direction, anchored where the
/// paragraph is aligned (`start` is the right end of right-to-left text), and opens again as the
/// same type in the same place.
#[test]
fn right_to_left_type_is_written_as_live_text() {
    let text = "\u{5D0}\u{5D1}\u{5D2} abc 12.";
    for (justify, anchor) in [(Justify::Auto, None), (Justify::Left, Some("end")), (Justify::Center, Some("middle")), (Justify::Right, None)] {
        for fewer_tspans in [false, true] {
            let d = bidi_doc(text, |t| t.para.justify = justify);
            let svg = export(&d, &ExportOptions { fewer_tspans, ..Default::default() });
            let tag = text_tag(&svg);
            assert!(tag.contains(" direction=\"rtl\""), "{justify:?}: {svg}");
            match anchor {
                Some(anchor) => assert!(tag.contains(&format!(" text-anchor=\"{anchor}\"")), "{justify:?}: {svg}"),
                None => assert!(!svg.contains("text-anchor"), "{justify:?}: {svg}"),
            }
            assert!(svg.contains(&format!("<tspan>{text}</tspan>")), "{justify:?}: {svg}");
            assert_reads_back(&d, &svg);
        }
    }
    // Spaces typed at the end are drawn left of the line and are not part of its alignment: the
    // line is anchored at its right end.
    for justify in [Justify::Auto, Justify::Left, Justify::Center, Justify::Right] {
        let d = bidi_doc("\u{5D0}\u{5D1}\u{5D2}  ", |t| t.para.justify = justify);
        let svg = export(&d, &ExportOptions::default());
        assert!(text_tag(&svg).contains(" direction=\"rtl\"") && !svg.contains("text-anchor"), "{justify:?}: {svg}");
        assert_reads_back(&d, &svg);
    }
    // A right-to-left word in left-to-right type.
    let d = bidi_doc("abc \u{5D0}\u{5D1}\u{5D2} def", |_| {});
    let svg = export(&d, &ExportOptions::default());
    assert!(!text_tag(&svg).contains("direction") && svg.contains("<tspan>abc \u{5D0}\u{5D1}\u{5D2} def</tspan>"), "{svg}");
    assert_reads_back(&d, &svg);
}

/// Lines aligned to different sides carry their own `text-anchor`. Lines whose order needs
/// different base directions keep their look as outlines, since a `<text>` has one.
#[test]
fn lines_of_bidirectional_type_share_one_base_direction() {
    let d = bidi_doc("\u{5D0}\u{5D1}\u{5D2}\nabc", |t| t.para.justify = Justify::Auto);
    let svg = export(&d, &ExportOptions::default());
    let lines: Vec<&str> = tspans(&svg).into_iter().filter(|t| attr(t, "x").is_some()).collect();
    assert_eq!(lines.len(), 2, "{svg}");
    assert!(text_tag(&svg).contains(" direction=\"rtl\""), "{svg}");
    assert!(lines[0].contains(" text-anchor=\"start\"") && lines[1].contains(" text-anchor=\"end\""), "{svg}");
    assert_reads_back(&d, &svg);

    // So do lines whose right-to-left words a reader that orders the whole `<text>` as one line
    // joins across the line break, which leaves the room of one line's word empty in the other.
    for text in ["\u{5D0}\u{5D1}\u{5D2} abc\nabc \u{5D0}\u{5D1}\u{5D2}", "abc \u{5D0}\u{5D1}\u{5D2}\n\u{5D3}\u{5D4}\u{5D5} def"] {
        let d = bidi_doc(text, |t| t.para.direction = Some(vectorcraft_doc::ParaDirection::LeftToRight));
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        let live = out.svg.contains("<text");
        // Both lines of the first text read left to right here, and no word meets another.
        assert_eq!(live, text.starts_with('\u{5D0}'), "{text}: {:?}: {}", out.warnings, out.svg);
        assert_ne!(live, out.warnings.iter().any(|w| w.contains("bidirectional")), "{text}: {:?}", out.warnings);
    }
    let d = bidi_doc("\u{5D0}\u{5D1}\u{5D2} abc\nabc \u{5D0}\u{5D1}\u{5D2}", |t| t.para.justify = Justify::Auto);
    let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
    assert!(!out.svg.contains("<text") && out.warnings.iter().any(|w| w.contains("bidirectional")), "{:?}: {}", out.warnings, out.svg);
}

/// Bidirectional type that a reader would draw differently keeps its look as outlines: a tab, letter
/// spacing on right-to-left characters, optical kerning, whole-point widths, a path, a Standard
/// composer.
#[test]
fn bidirectional_type_readers_draw_differently_is_outlined() {
    let hebrew = "\u{5D0}\u{5D1}\u{5D2}";
    let outlined = |name: &str, d: Document| {
        let svg = export(&d, &ExportOptions::default());
        assert!(!svg.contains("<text"), "{name}: {svg}");
    };
    outlined("tab", bidi_doc(&format!("{hebrew}\tabc"), |_| {}));
    outlined("tracking", bidi_doc(hebrew, |t| t.runs[0].style.tracking = 100.0));
    let cancel = |t: &mut TextObject| (t.runs[0].style.tracking, t.runs[0].style.kerning) = (100.0, Some(-100.0));
    outlined("tracking and kerning that cancel out", bidi_doc(hebrew, cancel));
    outlined("optical kerning", bidi_doc(hebrew, |t| t.runs[0].style.optical_kerning = true));
    outlined("whole-point widths", bidi_doc(hebrew, |t| t.fractional_widths = false));
    outlined("system layout", bidi_doc(hebrew, |t| t.system_layout = true));
    // On a straight path, where the characters stand as on a line, and one character on a slope.
    for (text, end) in [(hebrew, (280.0, 100.0)), ("\u{5D0}", (280.0, 180.0))] {
        let mut line = BezPath::new();
        line.move_to((20.0, 100.0));
        line.line_to(end);
        let path = PathData::from_bezpath(&line);
        outlined("on a path", bidi_doc(text, |t| t.kind = TextKind::OnPath { path, start: 0.0, end: None }));
    }
    outlined("composer", bidi_doc(hebrew, |t| t.para.composer = vectorcraft_doc::Composer::StandardEveryLine));
}

/// Right-to-left characters that a Standard composer sets in typed order are written as outlines, with
/// a warning, whatever their paragraph's direction is: a reader puts live text in reading order. Type
/// without such a character stays live, without the Character Direction that the composer doesn't use,
/// and where its paragraph is set right to left, Auto anchors it at its right end, on a path at the end
/// of the path.
#[test]
fn type_in_typed_order_is_outlined_where_a_reader_reorders_it() {
    use vectorcraft_doc::{Composer, ParaDirection};
    let path = TextKind::OnPath { path: PathData::from_bezpath(&level_path()), start: 0.0, end: None };
    let area = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0)) };
    // Where the live type is anchored: at `x`, or that far along its path.
    for (case, kind, end, offset) in [("point", TextKind::Point, 0.0, None), ("area", area, 100.0, None), ("path", path, 0.0, Some("100%"))] {
        for direction in [None, Some(ParaDirection::LeftToRight), Some(ParaDirection::RightToLeft)] {
            let written = |text: &str| {
                let d = bidi_doc(text, |t| {
                    t.kind = kind.clone();
                    (t.para.composer, t.para.direction, t.para.justify) = (Composer::StandardEveryLine, direction, Justify::Auto);
                    t.runs[0].style.char_direction = Some(ParaDirection::RightToLeft);
                });
                vectorcraft_svg::export_full(&d, &ExportOptions::default(), None)
            };
            // A left-to-right override keeps the order of the Arabic letters, which a reader joins.
            for text in ["(\u{5D0}\u{5D1}) 1", "\u{202D}\u{633}\u{644}\u{202C}"] {
                let out = written(text);
                let warned = out.warnings.iter().any(|w| w.contains("bidirectional"));
                assert!(!out.svg.contains("<text") && warned, "{text:?}, {case}, {direction:?}: {:?}: {}", out.warnings, out.svg);
            }
            let latin = written("(ab) 1");
            let tag = text_tag(&latin.svg);
            let right_to_left = direction == Some(ParaDirection::RightToLeft);
            assert!(latin.warnings.is_empty(), "{case}, {direction:?}: {:?}", latin.warnings);
            assert!(!latin.svg.contains("unicode-bidi"), "{case}, {direction:?}: {}", latin.svg);
            assert_eq!(tag.contains("text-anchor=\"end\""), right_to_left, "{case}, {direction:?}: {tag}");
            if let Some(offset) = offset {
                let at = if right_to_left { offset } else { "0%" };
                assert!(latin.svg.contains(&format!("startOffset=\"{at}\"")), "{direction:?}: {}", latin.svg);
            } else {
                let x = if right_to_left { end } else { 0.0 };
                assert!(attr(tag, "x").is_some_and(|at| (at - x).abs() < 0.01), "{case}, {direction:?}: {tag}");
            }
        }
    }
}

/// Type in a Standard composer that fits its path is live and anchored at the side Auto aligns it to.
/// Type of a right-to-left paragraph that overflows its path is written as outlines with any alignment.
/// Live type holds the characters that don't fit too, so type with a right-to-left one among them is
/// written as outlines.
#[test]
fn type_in_typed_order_that_overflows_its_path_is_outlined() {
    use ParaDirection::{LeftToRight, RightToLeft};
    use vectorcraft_doc::{Composer, ParaDirection};
    let long = "one two ".repeat(20);
    let hebrew = format!("{long}\u{5D0}");
    for (text, direction, justify, live) in [
        ("one", RightToLeft, Justify::Auto, Ok(("startOffset=\"100%\"", true))),
        (long.as_str(), LeftToRight, Justify::Auto, Ok(("startOffset=\"25%\"", false))),
        (long.as_str(), RightToLeft, Justify::Auto, Err("overflows its path")),
        (long.as_str(), RightToLeft, Justify::Left, Err("overflows its path")),
        (hebrew.as_str(), LeftToRight, Justify::Auto, Err("bidirectional")),
    ] {
        let mut overflow = false;
        let d = bidi_doc(text, |t| {
            t.kind = TextKind::OnPath { path: PathData::from_bezpath(&level_path()), start: 0.25, end: None };
            (t.para.composer, t.para.direction, t.para.justify) = (Composer::StandardEveryLine, Some(direction), justify);
            overflow = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).overflow;
        });
        let case = format!("{text}, {direction:?}, {justify:?}");
        assert_eq!(overflow, text != "one", "{case}");
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        match live {
            Ok((offset, at_end)) => {
                assert!(out.svg.contains(offset), "{case}: {}", out.svg);
                assert_eq!(text_tag(&out.svg).contains("text-anchor=\"end\""), at_end, "{case}: {}", out.svg);
            }
            Err(why) => {
                assert!(!out.svg.contains("<text"), "{case}: {}", out.svg);
                assert!(out.warnings.iter().any(|w| w.contains(why)), "{case}: {:?}", out.warnings);
            }
        }
    }
}

/// Area type in a Standard composer stays live where the paragraph with its right-to-left letters has no
/// room in the frame, as live type holds only the lines with room. Where that paragraph has room, the type
/// is written as outlines.
#[test]
fn right_to_left_letters_without_room_in_their_frame_leave_type_live() {
    for (height, overflow) in [(20.0, true), (60.0, false)] {
        let mut laid = false;
        let d = bidi_doc("Hello\n\u{5D0}\u{5D1}", |t| {
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, height)) };
            t.para.composer = vectorcraft_doc::Composer::StandardEveryLine;
            laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).overflow;
        });
        assert_eq!(laid, overflow, "{height}");
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        let warned = out.warnings.iter().any(|w| w.contains("bidirectional"));
        assert_eq!((out.svg.contains("Hello</"), warned), (overflow, !overflow), "{height}: {:?}: {}", out.warnings, out.svg);
    }
}

/// A paragraph break that ends type on an open path takes no room, so a line anchored at its middle or
/// its end is written without a space for it, also where Auto aligns the line to the path's end.
#[test]
fn a_break_that_ends_type_on_a_path_does_not_move_an_anchored_line() {
    use vectorcraft_doc::{Composer, ParaDirection};
    for (justify, anchor) in [(Justify::Auto, "end"), (Justify::Right, "end"), (Justify::Center, "middle")] {
        let d = bidi_doc("To\n", |t| {
            t.kind = TextKind::OnPath { path: PathData::from_bezpath(&level_path()), start: 0.25, end: None };
            (t.para.composer, t.para.direction, t.para.justify) = (Composer::StandardEveryLine, Some(ParaDirection::RightToLeft), justify);
            t.runs = vec![run("To", style(12.0)), run("\n", style(14.0))];
        });
        let svg = export(&d, &ExportOptions::default());
        assert!(text_tag(&svg).contains(&format!("text-anchor=\"{anchor}\"")), "{justify:?}: {svg}");
        let xml = usvg::roxmltree::Document::parse(&svg).unwrap();
        let path = xml.descendants().find(|n| n.has_tag_name("textPath")).unwrap();
        let text: String = path.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect();
        assert_eq!(text, "To", "{justify:?}: {svg}");
    }
}

/// A paragraph break between characters takes no room on a path, and live type has a space for it, so
/// right-to-left type with one in a Standard composer is written as outlines on an open path.
#[test]
fn right_to_left_type_on_an_open_path_with_a_paragraph_break_is_outlined() {
    use vectorcraft_doc::{Composer, ParaDirection};
    for (text, live) in [("A\nB", false), ("A B", true), ("AB\n", true)] {
        let d = bidi_doc(text, |t| {
            t.kind = TextKind::OnPath { path: PathData::from_bezpath(&level_path()), start: 0.0, end: None };
            (t.para.composer, t.para.direction, t.para.justify) = (Composer::StandardEveryLine, Some(ParaDirection::RightToLeft), Justify::Auto);
        });
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        let warned = out.warnings.iter().any(|w| w.contains("paragraph break"));
        assert_eq!((out.svg.contains("<text"), warned), (live, !live), "{text:?}: {:?}: {}", out.warnings, out.svg);
    }
}

/// A Character Direction is left out of the file where Standard composers, which don't use it, set all of
/// its run, also beside a paragraph with another composer. Type with a Standard paragraph is written as
/// outlines where another composer uses a Character Direction that sets a run right to left.
#[test]
fn a_character_direction_that_no_composer_uses_leaves_type_live() {
    use vectorcraft_doc::Composer::{EveryLine, StandardEveryLine};
    let directed = CharStyle { char_direction: Some(vectorcraft_doc::ParaDirection::RightToLeft), ..style(12.0) };
    let apart = [run("one\n", directed.clone()), run("two", style(12.0))];
    for (case, runs, composers, live) in [
        ("a run in the Standard paragraph", apart.to_vec(), [StandardEveryLine, EveryLine], true),
        ("a run in the other paragraph", apart.to_vec(), [EveryLine, StandardEveryLine], false),
        ("a run in both paragraphs", vec![run("one\ntwo", directed.clone())], [StandardEveryLine, EveryLine], false),
        (
            "an empty run in the other paragraph",
            vec![run("one\n", style(12.0)), run("", directed), run("two", style(12.0))],
            [StandardEveryLine, EveryLine],
            true,
        ),
    ] {
        let d = bidi_doc("one\ntwo", |t| {
            t.runs = runs;
            let styles = composers.map(|composer| vectorcraft_doc::ParaStyle { composer, ..t.para.clone() });
            t.set_paragraph_styles(styles.into());
        });
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        let warned = out.warnings.iter().any(|w| w.contains("bidirectional"));
        let written = (out.svg.contains("<text"), out.svg.contains("unicode-bidi"), warned);
        assert_eq!(written, (live, false, !live), "{case}: {}", out.svg);
    }
}

/// Numbers written in Arabic-Indic digits trade places in a reader when only spaces and signs are
/// between them, on a path too, so type with such numbers is written as outlines, whether the digits are
/// typed or the style's numeral system draws them. Type whose numbers a reader leaves in place is live.
#[test]
fn arabic_indic_numbers_that_a_reader_reorders_are_outlined() {
    use vectorcraft_doc::{Composer, Digits};
    for (text, digits, composer, live) in [
        ("12 / 34", Digits::Hindi, Composer::EveryLine, false),
        ("12\r34", Digits::Hindi, Composer::EveryLine, false),
        ("12 / 34", Digits::Hindi, Composer::StandardEveryLine, false),
        ("12\u{001e} / 34", Digits::Hindi, Composer::StandardEveryLine, false),
        ("\u{661}\u{662} / \u{663}\u{664}", Digits::Default, Composer::StandardEveryLine, false),
        ("12 / 34", Digits::Farsi, Composer::EveryLine, true),
        ("12/34", Digits::Hindi, Composer::EveryLine, true),
        ("12 and 34", Digits::Hindi, Composer::StandardEveryLine, true),
        ("12\n34", Digits::Hindi, Composer::EveryLine, true),
        ("12 \n/ 34", Digits::Hindi, Composer::EveryLine, false),
    ] {
        for on_path in [false, true] {
            let d = bidi_doc(text, |t| {
                (t.para.composer, t.runs[0].style.digits) = (composer, digits);
                if on_path {
                    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&level_path()), start: 0.0, end: None };
                }
            });
            // A path's one line has a space for the paragraph break.
            let live = live && !(on_path && text.contains('\n'));
            let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
            let warned = out.warnings.iter().any(|w| w.contains("bidirectional"));
            assert_eq!((out.svg.contains("<text"), warned), (live, !live), "{text}, {digits:?}, on a path {on_path}: {}", out.svg);
        }
    }
}

/// A word wider than its area frame wraps between two letters. Arabic letters keep the joined forms
/// there that a reader, which draws each line on its own, doesn't give them, so the type keeps its look
/// as outlines, also when the letter before the wrap has a mark. Hebrew letters don't join and stay live.
#[test]
fn an_arabic_word_wrapped_between_its_letters_is_outlined() {
    for (letter, live) in [("\u{628}", false), ("\u{628}\u{64E}", false), ("\u{5D0}", true)] {
        let d = area_doc(vec![run(&letter.repeat(24), style(12.0))], 60.0, Justify::Auto);
        let text = only_text(&d);
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
        assert!(lay.lines.len() > 1, "{letter}: the word doesn't wrap: {:?}", lay.lines);
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        assert_eq!(out.svg.contains("<text"), live, "{letter}: {:?}: {}", out.warnings, out.svg);
        assert_ne!(live, out.warnings.iter().any(|w| w.contains("bidirectional")), "{letter}: {:?}", out.warnings);
    }
}

/// An Arabic word with a style change between two of its letters keeps its look as outlines: some
/// readers don't join letters across a `<tspan>`. A change at a space or between Hebrew letters stays
/// live.
#[test]
fn an_arabic_word_with_a_style_change_between_its_letters_is_outlined() {
    let underlined = || CharStyle { underline: true, ..style(12.0) };
    for (first, second, live) in
        [("\u{628}\u{628}", "\u{628}\u{628}", false), ("\u{628}\u{628} ", "\u{628}\u{628}", true), ("\u{5D0}\u{5D1}", "\u{5D2}\u{5D3}", true)]
    {
        let d = bidi_doc("", |t| t.runs = vec![run(first, style(12.0)), run(second, underlined())]);
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        assert_eq!(out.svg.contains("<text"), live, "{first} {second}: {:?}: {}", out.warnings, out.svg);
        assert_ne!(live, out.warnings.iter().any(|w| w.contains("bidirectional")), "{first} {second}: {:?}", out.warnings);
    }
}

/// An embedded subset holds no mirrored forms and no kerning: a bracket drawn right to left, and a
/// left-to-right pair the font kerns (A followed by V), keep their look as outlines when fonts are
/// embedded, and are live text when they are not. A full stop is its own mirror image and stays live.
#[test]
fn embedded_fonts_keep_the_mirrored_forms_and_kerning_of_bidirectional_type() {
    use vectorcraft_text::test_fonts::{PAIR_KERNING_FAMILY, pair_kerning_font};
    vectorcraft_text::FontDb::global().add_font(pair_kerning_font().unwrap());
    let rtl = |text: &str| {
        bidi_doc(text, |t| {
            t.para.direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
            t.runs[0].style.font_family = PAIR_KERNING_FAMILY.into();
        })
    };
    for (text, embed_fonts, live) in
        [("(abc", false, true), ("(abc", true, false), ("abc.", true, true), ("AV.", false, true), ("AV.", true, false), ("VA.", true, true)]
    {
        let d = rtl(text);
        let svg = export(&d, &ExportOptions { embed_fonts, ..Default::default() });
        assert_eq!(svg.contains("<text"), live, "{text} {embed_fonts}: {svg}");
        if live && !embed_fonts {
            assert_reads_back(&d, &svg);
        }
    }
}

/// A run set Left to Right keeps its Character Direction when its SVG is opened again, on a line
/// and on a path.
#[test]
fn character_direction_reads_back() {
    use vectorcraft_doc::ParaDirection;
    let ltr = CharStyle { char_direction: Some(ParaDirection::LeftToRight), ..style(12.0) };
    let mut on_path = TextObject::point(Point::ZERO, "", style(12.0));
    on_path.runs = vec![run("Due ", style(12.0)), run("21 10 2026", ltr.clone())];
    let mut line = BezPath::new();
    line.move_to((20.0, 100.0));
    line.line_to((280.0, 100.0));
    on_path.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    let mut path_doc = Document::new(300.0, 200.0);
    let n = Node::new(path_doc.alloc_id(), NodeKind::Text(Box::new(on_path)));
    let l = path_doc.layers[0].id;
    path_doc.insert(Some(l), 0, n).unwrap();
    let area = area_doc(vec![run("Due ", style(12.0)), run("21 10 2026", ltr), run(" ok", style(12.0))], 280.0, Justify::Left);
    for (name, d) in [("area", area), ("path", path_doc)] {
        let svg = export(&d, &ExportOptions::default());
        let back = vectorcraft_svg::import(&svg).unwrap_or_else(|e| panic!("{name}: {e}\n{svg}"));
        let mut texts = vec![];
        back.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                texts.push((**t).clone());
            }
        });
        assert_eq!(texts.len(), 1, "{name}: {svg}");
        let t = &texts[0];
        let dir = |part: &str| t.runs.iter().find(|r| r.text.contains(part)).map(|r| r.style.char_direction);
        assert_eq!(dir("2026"), Some(Some(ParaDirection::LeftToRight)), "{name}: {:?}\n{svg}", t.runs);
        assert_eq!(dir("Due"), Some(None), "{name}: {:?}", t.runs);
    }
}

/// Digits are written as drawn: the style's numeral system, not the digits that were typed (as
/// All Caps writes capitals).
#[test]
fn digits_are_written_as_drawn() {
    use vectorcraft_doc::Digits;
    let hindi = CharStyle { digits: Digits::Hindi, ..style(12.0) };
    let farsi = CharStyle { digits: Digits::Farsi, ..style(12.0) };
    let d = area_doc(vec![run("page 3, ", style(12.0)), run("page 4, ", hindi), run("page ٥", farsi)], 280.0, Justify::Left);
    let svg = export(&d, &ExportOptions::default());
    let text = svg.as_str();
    assert!(text.contains("page 3,"), "typed Western digits stay in Default: {svg}");
    assert!(text.contains("page ٤,"), "Hindi draws 4 as ٤: {svg}");
    assert!(text.contains("page ۵"), "Farsi draws ٥ as ۵: {svg}");
    assert!(!text.contains("page 4") && !text.contains("page ٥"), "{svg}");
}

/// Type on a path is written as drawn too: capitals for All Caps, the style's Digits and no soft
/// hyphens. A run of soft hyphens alone writes no character, so it carries no `dy`.
#[test]
fn type_on_a_path_is_written_as_drawn() {
    let caps = CharStyle { all_caps: true, ..style(12.0) };
    let hindi = CharStyle { digits: vectorcraft_doc::Digits::Hindi, ..style(12.0) };
    let up = CharStyle { baseline_shift: 5.0, ..style(12.0) };
    let runs = vec![run("page ", style(12.0)), run("stra\u{ad}ße ", caps), run("\u{ad}", up), run("& 4", hindi)];
    let out = vectorcraft_svg::export_full(&path_doc(runs, &level_path()), &ExportOptions::default(), None);
    assert!(out.svg.contains("<textPath"), "{}", out.svg);
    let written: Vec<&str> = out.svg.split("<tspan").skip(1).filter_map(|s| s.split_once('>')?.1.split_once("</tspan>").map(|(t, _)| t)).collect();
    assert_eq!(written, ["page ", "STRASSE ", "", "&amp; ٤"], "{}", out.svg);
    assert_eq!(tspans(&out.svg).iter().map(|t| attr(t, "dy")).collect::<Vec<_>>(), [None; 4], "{}", out.svg);
}

/// The layout adds tracking once after a character that All Caps shows as several, and a viewer draws
/// each capital where the canvas does.
#[test]
fn tracked_capitals_of_one_character_are_drawn_where_the_canvas_draws_them() {
    let caps = CharStyle { all_caps: true, tracking: 200.0, ..style(20.0) };
    let d = area_doc(vec![run("H\u{df}n n", caps)], 280.0, Justify::Left);
    let t = the_text(&d);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let canvas: Vec<Point> = lay.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| t.xf * g.xf * Point::ZERO).collect();
    assert_eq!(canvas.len(), 5, "H, the two capitals and the two others");
    let (_, faces) = canvas_glyph_positions(&d);
    for fewer_tspans in [false, true] {
        let svg = export(&d, &ExportOptions { fewer_tspans, ..Default::default() });
        let viewer: Vec<Point> = viewer_glyph_positions(&svg, &faces).into_iter().map(|(_, at, _)| at).collect();
        assert_eq!(viewer.len(), canvas.len(), "{svg}");
        assert!(viewer.iter().zip(&canvas).all(|(a, b)| a.distance(*b) < 0.05), "{viewer:?} vs {canvas:?}: {svg}");
    }
}

/// On a path and beside right-to-left characters, the capitals before the last of one character are
/// written without letter spacing too.
#[test]
fn tracked_capitals_of_one_character_have_one_letter_space() {
    let caps = CharStyle { all_caps: true, tracking: 200.0, ..style(12.0) };
    let on_path = path_doc(vec![run("a\u{df}b", caps.clone())], &level_path());
    let bidi = area_doc(vec![run("\u{5d0}\u{5d1} ", style(12.0)), run("a\u{df}b", caps)], 280.0, Justify::Left);
    // The spacing a `<tspan>` gives itself: the `<text>` has that of its first run.
    for (d, expected) in [
        (on_path, vec![("A", None), ("S", Some(0.0)), ("SB", None)]),
        (bidi, vec![("\u{5d0}\u{5d1} ", None), ("A", Some(2.4)), ("S", None), ("SB", Some(2.4))]),
    ] {
        let svg = export(&d, &ExportOptions::default());
        let written: Vec<(&str, Option<f64>)> = svg
            .split("<tspan")
            .skip(1)
            .filter_map(|s| {
                let (tag, rest) = s.split_once('>')?;
                Some((rest.split_once("</tspan>")?.0, attr(tag, "letter-spacing")))
            })
            .filter(|(text, _)| !text.contains('<'))
            .collect();
        assert_eq!(written, expected, "{svg}");
    }
}

/// A character drawn with a chosen glyph is written as outlines: a reader's `<text>` would draw the
/// default glyph.
#[test]
fn a_chosen_glyph_is_written_as_outlines() {
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font, unencoded_glyphs};
    let db = vectorcraft_text::FontDb::global();
    db.add_font(alternates_font(true).unwrap());
    let [u1, ..] = unencoded_glyphs().unwrap();
    let face = db.face(alternates_family(true), "Regular").unwrap();
    let plain = CharStyle { font_family: alternates_family(true).into(), ..style(12.0) };
    let chosen = CharStyle { glyph_alternate: Some(face.choice('a', u1)), ..plain.clone() };
    let svg = export(&area_doc(vec![run("xay", plain.clone())], 280.0, Justify::Left), &ExportOptions::default());
    assert!(svg.contains("<text"), "without a choice the text stays live: {svg}");
    let d = area_doc(vec![run("x", plain.clone()), run("a", chosen), run("y", plain)], 280.0, Justify::Left);
    let svg = export(&d, &ExportOptions::default());
    assert!(!svg.contains("<text") && svg.contains("<path"), "{svg}");
}

/// Type with an Adjust Diacritic Position is written as outlines: a reader's `<text>` would draw
/// the marks where the font puts them.
#[test]
fn moved_diacritics_are_written_as_outlines() {
    let svg = export(&area_doc(vec![run("re\u{301}sume\u{301}", style(12.0))], 280.0, Justify::Left), &ExportOptions::default());
    assert!(svg.contains("<text"), "without a moved mark the text stays live: {svg}");
    for moved in [CharStyle { diacritic_horizontal: 100.0, ..style(12.0) }, CharStyle { diacritic_vertical: -100.0, ..style(12.0) }] {
        let d = area_doc(vec![run("re\u{301}", style(12.0)), run("sume\u{301}", moved)], 280.0, Justify::Left);
        let svg = export(&d, &ExportOptions::default());
        assert!(!svg.contains("<text") && svg.contains("<path"), "{svg}");
    }
}

/// A run whose font size measures the cap height is written at the em size it is drawn at: 14 pt
/// measuring a 0.7 em cap height is `font-size="20"`, after a 12 pt run measuring the em box,
/// which takes the `<text>` element's 12.
#[test]
fn font_height_reference_writes_the_size_drawn() {
    use vectorcraft_doc::FontHeightReference;
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let em_box = CharStyle { font_family: HEIGHT_FAMILY.into(), ..style(12.0) };
    let cap = CharStyle { size: 14.0, font_height_reference: FontHeightReference::CapHeight, ..em_box.clone() };
    let d = area_doc(vec![run("Hx ", em_box), run("Hx", cap)], 280.0, Justify::Left);
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains("font-size=\"12\" fill"), "{svg}");
    let sizes: Vec<_> = tspans(&svg).iter().map(|t| attr(t, "font-size")).collect();
    assert_eq!(sizes, [None, Some(20.0)], "{svg}");
}

#[test]
fn fewer_tspans_writes_one_per_line() {
    let bold = CharStyle { font_style: "Bold".into(), ..style(12.0) };
    let runs = vec![run("one ", style(12.0)), run("two", bold), run(" three\nfour", style(12.0))];
    let d = area_doc(runs, 280.0, Justify::Left);
    let full = export(&d, &ExportOptions::default());
    let fewer = export(&d, &ExportOptions { fewer_tspans: true, ..Default::default() });
    let placed = |s: &str| tspans(s).iter().filter(|t| attr(t, "y").is_some()).count();
    assert_eq!(placed(&full), 4, "{full}");
    assert_eq!(placed(&fewer), 2, "one positioned tspan per line: {fewer}");
    assert!(fewer.contains("font-weight=\"bold\""), "style changes stay: {fewer}");
    assert!(fewer.len() < full.len());
}

#[test]
fn justified_lines_place_each_word() {
    let d = area_doc(vec![run("aa bb cc dd ee ff gg hh ii jj kk ll", style(12.0))], 90.0, Justify::JustifyLeft);
    let svg = export(&d, &ExportOptions::default());
    let first_line_y = attr(tspans(&svg)[0], "y").unwrap();
    let words = tspans(&svg).iter().filter(|t| attr(t, "y") == Some(first_line_y)).count();
    assert!(words >= 3, "{svg}");
}

#[test]
fn rotated_characters_round_trip_at_their_drawn_pens() {
    let runs = [0.0, 30.0, 90.0, -20.0, 0.0]
        .into_iter()
        .zip(["A", "B", "V", "Y", "Z"])
        .map(|(rotation, src)| run(src, CharStyle { rotation, ..style(20.0) }))
        .collect();
    let d = area_doc(runs, 260.0, Justify::Center);
    let pens = |t: &TextObject| {
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).glyphs.iter().map(|g| t.xf * (g.xf * g.pivot)).collect::<Vec<_>>()
    };
    let expected = pens(&the_text(&d));
    for fewer_tspans in [false, true] {
        let svg = export(&d, &ExportOptions { fewer_tspans, ..Default::default() });
        assert!(!svg.contains("text-anchor="), "{svg}");
        assert_eq!(svg.matches(" rotate=").count(), 3, "{svg}");
        let viewer = viewer_glyph_positions(&svg, &[]);
        assert_eq!(viewer.len(), expected.len(), "{svg}");
        assert!(viewer.iter().zip(&expected).all(|((_, p, _), q)| p.distance(*q) < 0.02), "{viewer:?} vs {expected:?}");
        let back = the_text(&vectorcraft_svg::import(&svg).unwrap());
        assert_eq!(back.plain_text(), "ABVYZ");
        let actual = pens(&back);
        assert_eq!(expected.len(), actual.len());
        assert!(expected.iter().zip(&actual).all(|(a, b)| a.distance(*b) < 0.02), "{expected:?} vs {actual:?}: {svg}");
    }
}

#[test]
fn the_hyphen_after_turned_letters_is_written_where_it_is_drawn() {
    for (rotation, h_scale) in [(90.0, 100.0), (30.0, 150.0)] {
        let turned = CharStyle { rotation, h_scale, ..style(20.0) };
        let d = area_doc(vec![run("tele\u{ad}phone", turned)], 130.0, Justify::Left);
        let svg = export(&d, &ExportOptions::default());
        let (canvas, faces) = canvas_glyph_positions(&d);
        let viewer = viewer_glyph_positions(&svg, &faces);
        let hyphen = |drawn: &[Drawn]| drawn.iter().find(|(s, _, _)| s == "-").map(|(_, at, scale)| (*at, *scale)).expect("the word breaks");
        let ((v, v_scale), (c, c_scale)) = (hyphen(&viewer), hyphen(&canvas));
        assert!(v.distance(c) < 0.05 && (v_scale - c_scale).abs() < 1e-4, "{v:?} vs {c:?}: {svg}");
    }
}

#[test]
fn a_half_turned_first_character_round_trips_on_the_same_line() {
    let turned = CharStyle { rotation: 180.0, ..style(40.0) };
    let d = area_doc(vec![run("H", turned.clone()), run("ELLO", style(40.0))], 260.0, Justify::Left);
    let (expected, faces) = canvas_glyph_positions(&d);
    let dy = expected[0].1.y - expected[1].1.y;
    assert!(-dy > turned.effective_leading() * 0.5, "the turned pen would look like a separate line");
    for fewer_tspans in [false, true] {
        let svg = export(&d, &ExportOptions { fewer_tspans, ..Default::default() });
        let tags = tspans(&svg);
        let first = tags.iter().position(|tag| attr(tag, "rotate") == Some(-180.0)).expect("a positioned turned character");
        let y = attr(tags[first], "y").expect("the turned character's baseline");
        assert_eq!(Some(y), attr(tags[first + 1], "y"), "{svg}");
        assert!((attr(tags[first], "dy").expect("the turned pen's offset") - dy).abs() < 0.02, "{svg}");
        let viewer = viewer_glyph_positions(&svg, &faces);
        assert_eq!(viewer.len(), expected.len(), "{svg}");
        assert!(viewer.iter().zip(&expected).all(|((_, p, _), (_, q, _))| p.distance(*q) < 0.02), "{viewer:?} vs {expected:?}");

        let imported = vectorcraft_svg::import(&svg).unwrap();
        let t = the_text(&imported);
        assert_eq!(t.plain_text(), "HELLO");
        assert_eq!(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).lines.len(), 1);
        let (actual, _) = canvas_glyph_positions(&imported);
        assert_eq!(actual.len(), expected.len(), "{svg}");
        assert!(actual.iter().zip(&expected).all(|((_, p, _), (_, q, _))| p.distance(*q) < 0.02), "{actual:?} vs {expected:?}");
    }
}

/// The only type in `d`.
fn the_text(d: &Document) -> TextObject {
    d.layers[0].children().unwrap().iter().find_map(|n| if let NodeKind::Text(t) = &n.kind { Some((**t).clone()) } else { None }).unwrap()
}

/// A drawn character: its text, where its first glyph is drawn, and the glyph's horizontal scale
/// (font units to user space).
type Drawn = (String, Point, f64);

/// Each character a usvg draws from `svg` (with the bundled font and the font files of `faces`)
/// and how it draws the character's first glyph, in SVG user space and text order; spaces and
/// tabs are left out.
fn viewer_glyph_positions(svg: &str, faces: &[Arc<vectorcraft_text::FontFace>]) -> Vec<Drawn> {
    let mut db = usvg::fontdb::Database::new();
    let sans = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/SourceSans3-Regular.ttf");
    db.load_font_data(std::fs::read(sans).unwrap());
    for f in faces {
        db.load_font_data(f.file_data().to_vec());
    }
    let opt = usvg::Options { fontdb: Arc::new(db), ..Default::default() };
    let tree = usvg::Tree::from_str(svg, &opt).unwrap();
    fn walk(g: &usvg::Group, out: &mut Vec<Drawn>) {
        for n in g.children() {
            match n {
                usvg::Node::Group(g) => walk(g, out),
                usvg::Node::Text(t) => {
                    for g in t.layouted().iter().flat_map(|span| &span.positioned_glyphs) {
                        if g.text.trim().is_empty() {
                            continue;
                        }
                        let m = t.abs_transform().pre_concat(g.transform());
                        out.push((g.text.clone(), Point::new(m.tx as f64, m.ty as f64), m.sx as f64));
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = vec![];
    walk(tree.root(), &mut out);
    out
}

/// Each character the canvas draws of the only type in `d` and how it draws the character's
/// first glyph, in document space and text order (spaces and tabs left out), with the faces
/// it draws them in.
fn canvas_glyph_positions(d: &Document) -> (Vec<Drawn>, Vec<Arc<vectorcraft_text::FontFace>>) {
    let t = the_text(d);
    let db = vectorcraft_text::FontDb::global();
    let lay = vectorcraft_text::layout(db, &t);
    let plain = t.plain_text();
    let mut out: Vec<Drawn> = vec![];
    let mut faces: Vec<Arc<vectorcraft_text::FontFace>> = vec![];
    let mut last = None;
    for (i, g) in lay.glyphs.iter().enumerate() {
        let mut text = lay.marker_text(i).unwrap_or_else(|| if g.len == 0 { "-" } else { &plain[g.byte..g.byte + g.len] }).to_string();
        // A list marker's characters each have a glyph of their own in these tests, in order.
        if let Some(m) = lay.marker_of(i).filter(|m| i != m.tab) {
            let k = (m.glyphs.start..i).filter(|&j| j != m.tab).count();
            text = m.text.chars().nth(k).map(String::from).unwrap_or_default();
        }
        if text.trim().is_empty() || (g.len > 0 && last == Some(g.byte)) {
            continue;
        }
        // A list marker's glyphs (length 0) start no cluster.
        last = (g.len > 0).then_some(g.byte);
        if let Some(f) = db.face_by_id(g.font_id).filter(|f| !faces.iter().any(|o| o.id() == f.id())) {
            faces.push(f);
        }
        let m = t.xf * g.xf;
        out.push((text.to_string(), m * Point::ZERO, m.as_coeffs()[0]));
    }
    (out, faces)
}

/// Asserts that a viewer draws every character of `d`'s live SVG text where the canvas draws it,
/// as wide as the canvas draws it.
fn assert_drawn_in_place(d: &Document) {
    let (svg, canvas, viewer) = assert_placed(d);
    for ((s, _, vs), (_, _, cs)) in viewer.iter().zip(&canvas) {
        assert!((vs / cs - 1.0).abs() < 0.002, "{s}: the viewer scales it by {vs}, the canvas by {cs}: {svg}");
    }
}

/// Asserts that a viewer draws every character of `d`'s live SVG text at the point where the canvas
/// draws it. Returns the SVG and the characters as the canvas and as the viewer draw them.
fn assert_placed(d: &Document) -> (String, Vec<Drawn>, Vec<Drawn>) {
    let svg = export(d, &ExportOptions::default());
    let (canvas, faces) = canvas_glyph_positions(d);
    let viewer = viewer_glyph_positions(&svg, &faces);
    let chars = |v: &[Drawn]| v.iter().map(|(s, _, _)| s.as_str()).collect::<String>();
    assert_eq!(chars(&viewer), chars(&canvas), "{svg}");
    for ((s, v, _), (_, c, _)) in viewer.iter().zip(&canvas) {
        assert!((v.x - c.x).abs() < 0.05 && (v.y - c.y).abs() < 0.05, "{s}: the viewer draws it at {v:?}, the canvas at {c:?}: {svg}");
    }
    (svg, canvas, viewer)
}

/// [`assert_drawn_in_place`] for tracked type of `size` points whose characters are each written in a
/// `<tspan>` with a `textLength`. That length holds the letter spacing after the character
/// (<https://www.w3.org/TR/SVG2/text.html#TextElementTextLengthAttribute>). usvg divides it by the
/// character's own width alone, so the width comes from the file and the font's advance instead.
fn assert_tracked_in_place(d: &Document, size: f64) {
    let (svg, canvas, _) = assert_placed(d);
    let (_, faces) = canvas_glyph_positions(d);
    let [face] = faces.as_slice() else { panic!("one face draws the type") };
    let spacing = attr(&svg, "letter-spacing").expect("the type is tracked");
    let tags = tspans(&svg);
    assert_eq!(tags.len(), canvas.len(), "{svg}");
    let unit = size / face.units_per_em();
    for (tag, (s, _, scale)) in tags.iter().zip(&canvas) {
        assert!(tag.contains(" lengthAdjust=\"spacingAndGlyphs\""), "{s}: the length stretches the character: {svg}");
        let advance = face.advance(face.glyph_for(s.chars().next().unwrap())) * unit + spacing;
        let stretched = attr(tag, "textLength").expect("a length to stretch to") / advance * unit;
        assert!((stretched / scale - 1.0).abs() < 0.002, "{s}: the file scales it by {stretched}, the canvas by {scale}: {svg}");
    }
}

/// Bullets: live text writes each list paragraph's bullet as its character before the paragraph's
/// text, not as a hyphen, and a viewer draws the bullet and the text where the canvas draws them.
#[test]
fn bullets_are_written_as_their_characters_where_they_are_drawn() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    for (bullet, character) in [(Bullet::Dot, "\u{2022}"), (Bullet::Dash, "\u{2013}"), (Bullet::Square, "\u{25AA}")] {
        let mut t = TextObject::point(Point::new(20.0, 20.0), "alpha beta gamma delta epsilon\nzeta", style(12.0));
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 160.0)) };
        t.para.list = Some(ParaList::bulleted(bullet));
        t.para.left_indent = 18.0;
        t.para.first_line_indent = -18.0;
        let mut d = Document::new(300.0, 200.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.matches(character).count(), 2, "one bullet before each paragraph: {svg}");
        assert!(svg.find(character) < svg.find("alpha") && !svg.contains(">-<") && !svg.contains("-alpha"), "{svg}");
        if bullet == Bullet::Dot {
            assert_drawn_in_place(&d);
        }
    }
    // A raised and rotated first character: the bullet is written on the baseline, upright.
    let raised = CharStyle { baseline_shift: 4.0, rotation: 20.0, ..style(12.0) };
    let mut t = TextObject::point(Point::new(20.0, 20.0), "", style(12.0));
    t.runs = vec![run("R", raised), run("aised", style(12.0))];
    t.para.list = Some(ParaList::bulleted(Bullet::Dot));
    let mut d = Document::new(300.0, 200.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let svg = export(&d, &ExportOptions::default());
    // Each `<tspan …>` start tag with the text after it.
    let pieces: Vec<(&str, &str)> = svg.split("<tspan").skip(1).filter_map(|p| p.split_once('>')).collect();
    let (tag, _) = pieces.iter().find(|(_, text)| text.starts_with('\u{2022}')).expect("the bullet's tspan");
    assert!(!tag.contains("dy=") && !tag.contains("rotate="), "{svg}");
    assert!(
        pieces.iter().any(|(tag, text)| {
            text.starts_with('R')
                && attr(tag, "x").is_some()
                && attr(tag, "y").is_some()
                && attr(tag, "dy").is_some_and(|dy| dy < 0.0)
                && attr(tag, "rotate") == Some(-20.0)
        }),
        "the R keeps its shift and rotation: {svg}"
    );
    // Horizontally scaled type: a viewer stretches the bullet to the bullet's own width, not to the
    // gap after it.
    let mut t = TextObject::point(Point::new(20.0, 20.0), "Narrow", CharStyle { h_scale: 50.0, ..style(12.0) });
    t.para.list = Some(ParaList::bulleted(Bullet::Dot));
    t.para.left_indent = 18.0;
    t.para.first_line_indent = -18.0;
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let width = lay.glyphs[lay.markers[0].glyphs.start].advance;
    let mut d = Document::new(300.0, 200.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let svg = export(&d, &ExportOptions::default());
    let pieces: Vec<(&str, &str)> = svg.split("<tspan").skip(1).filter_map(|p| p.split_once('>')).collect();
    let (tag, text) = pieces.iter().find(|(_, text)| text.starts_with('\u{2022}')).expect("the bullet's tspan");
    let length: f64 = tag.split("textLength=\"").nth(1).and_then(|r| r.split('"').next()).and_then(|v| v.parse().ok()).expect("a textLength");
    assert!(text.starts_with("\u{2022}<") && (length - width).abs() < 0.01, "the bullet alone, {width} wide: {svg}");
    // Underlined text: the underline is the text's, not the bullet's.
    let mut t = TextObject::point(Point::new(20.0, 20.0), "Underlined", CharStyle { underline: true, ..style(12.0) });
    t.para.list = Some(ParaList::bulleted(Bullet::Dot));
    let mut d = Document::new(300.0, 200.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let svg = export(&d, &ExportOptions::default());
    let text_tag = svg.split("<text").nth(1).and_then(|p| p.split('>').next()).expect("a <text>");
    let pieces: Vec<(&str, &str)> = svg.split("<tspan").skip(1).filter_map(|p| p.split_once('>')).collect();
    let (bullet_tag, _) = pieces.iter().find(|(_, text)| text.starts_with('\u{2022}')).expect("the bullet's tspan");
    assert!(!text_tag.contains("text-decoration") && !bullet_tag.contains("text-decoration"), "{svg}");
    assert!(pieces.iter().any(|(tag, text)| text.starts_with("Underlined") && tag.contains("text-decoration=\"underline\"")), "{svg}");
    // Type on a path with a bullet is written as outlines, with a warning: a `<textPath>` holds the
    // characters of the text only.
    for list in [None, Some(ParaList::bulleted(Bullet::Dot))] {
        let mut line = BezPath::new();
        line.move_to((0.0, 50.0));
        line.line_to((250.0, 50.0));
        let mut t = TextObject::point(Point::new(20.0, 20.0), "Path", style(12.0));
        t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
        t.para.list = list;
        let mut d = Document::new(300.0, 200.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        let warned = out.warnings.iter().any(|w| w.contains("bullets"));
        assert_eq!((out.svg.contains("<textPath"), warned), (list.is_none(), list.is_some()), "{:?}", out.warnings);
    }
}

/// Numbered lists: live text writes each list paragraph's number and period before the
/// paragraph's text, and a viewer draws them where the canvas draws them. Type on a path with
/// numbers is written as outlines, with a warning.
#[test]
fn numbers_are_written_as_their_characters_where_they_are_drawn() {
    use vectorcraft_doc::text::{NumberStyle, ParaList};
    let doc = |t: TextObject| {
        let mut d = Document::new(300.0, 200.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        d
    };
    let mut t = TextObject::point(Point::new(20.0, 20.0), "alpha beta gamma delta epsilon\nzeta\neta", style(12.0));
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 160.0)) };
    t.para.list = Some(ParaList::numbered(NumberStyle::UpperRoman));
    t.para.left_indent = 18.0;
    t.para.first_line_indent = -18.0;
    let d = doc(t);
    let svg = export(&d, &ExportOptions::default());
    let at = |s: &str| svg.find(s).unwrap_or_else(|| panic!("{s} in {svg}"));
    assert!(at(">I.\t<") < at("alpha") && at("alpha") < at(">II.\t<") && at(">II.\t<") < at("zeta") && at("zeta") < at(">III.\t<"), "{svg}");
    assert!(!svg.contains(">-<"), "{svg}");
    assert_drawn_in_place(&d);
    // Aligned right: the gap comes before each number, which a viewer draws where the canvas does,
    // against the text.
    let mut t = TextObject::point(Point::new(20.0, 20.0), "alpha beta gamma delta epsilon\nzeta\neta", style(12.0));
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 160.0)) };
    t.para.list = Some(ParaList::numbered(NumberStyle::UpperRoman).aligned(vectorcraft_doc::text::ListAlign::Right));
    t.para.left_indent = 18.0;
    t.para.first_line_indent = -18.0;
    let d = doc(t);
    let svg = export(&d, &ExportOptions::default());
    assert!(svg.contains(">III.<") && !svg.contains(">III.\t<") && !svg.contains(">-<"), "{svg}");
    assert_drawn_in_place(&d);
    let mut line = BezPath::new();
    line.move_to((0.0, 50.0));
    line.line_to((250.0, 50.0));
    let mut t = TextObject::point(Point::new(20.0, 20.0), "Path", style(12.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    t.para.list = Some(ParaList::numbered(NumberStyle::Arabic));
    let out = vectorcraft_svg::export_full(&doc(t), &ExportOptions::default(), None);
    assert!(!out.svg.contains("<textPath") && out.warnings.iter().any(|w| w.contains("numbers")), "{:?}", out.warnings);
}

/// A Justify All line without word spaces spreads its letters; live text keeps the gaps, with
/// tracking and manual kerning too.
#[test]
fn justify_all_lines_keep_their_letter_gaps() {
    let tracked = CharStyle { tracking: 80.0, ..style(12.0) };
    let kerned = CharStyle { kerning: Some(-40.0), ..style(12.0) };
    for runs in [vec![run("abcdefgh", style(12.0))], vec![run("abc", style(12.0)), run("def", tracked), run("ghi", kerned)]] {
        let d = area_doc(runs, 200.0, Justify::JustifyAll);
        assert_drawn_in_place(&d);
    }
}

/// Justification…: Desired word and letter spacing and glyph scaling, and the ranges a justified
/// line uses, are written so a viewer draws each character where and as wide as the canvas does.
#[test]
fn justification_spacing_and_glyph_scaling_are_drawn_in_place() {
    use vectorcraft_doc::JustificationOptions;
    let text = "Typography arranges type to make written language legible and readable";
    for (justify, j) in [
        (
            Justify::Left,
            JustificationOptions { word_spacing: [0.0, 180.0, 200.0], letter_spacing: [0.0, 10.0, 10.0], ..JustificationOptions::default() },
        ),
        (Justify::Left, JustificationOptions { glyph_scaling: [50.0, 120.0, 200.0], ..JustificationOptions::default() }),
        (
            Justify::JustifyLeft,
            JustificationOptions {
                word_spacing: [100.0, 100.0, 100.0],
                letter_spacing: [0.0, 0.0, 5.0],
                glyph_scaling: [95.0, 100.0, 110.0],
                ..JustificationOptions::default()
            },
        ),
    ] {
        assert_drawn_in_place(&area_doc_justified(vec![run(text, style(12.0))], 160.0, justify, j));
    }
}

/// Type on a path with Justification…'s Desired word or letter spacing or glyph scaling is outlined
/// with a warning, since a `<textPath>` places its characters one after the other at their own
/// advances. With the default Desired values it stays a `<textPath>`.
#[test]
fn justification_spacing_on_a_path_is_outlined() {
    use vectorcraft_doc::JustificationOptions;
    let doc = |j: JustificationOptions| {
        let mut t = TextObject::point(Point::ZERO, "HO HO", style(12.0));
        t.para.justification = j;
        let mut line = BezPath::new();
        line.move_to((20.0, 100.0));
        line.line_to((280.0, 100.0));
        t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
        let mut d = Document::new(300.0, 200.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        vectorcraft_svg::export_full(&d, &ExportOptions::default(), None)
    };
    let out = doc(JustificationOptions::default());
    assert!(out.svg.contains("<textPath") && out.warnings.is_empty(), "{:?}", out.warnings);
    for j in [
        JustificationOptions { word_spacing: [0.0, 200.0, 300.0], ..JustificationOptions::default() },
        JustificationOptions { letter_spacing: [0.0, 50.0, 50.0], ..JustificationOptions::default() },
        JustificationOptions { glyph_scaling: [50.0, 150.0, 200.0], ..JustificationOptions::default() },
    ] {
        let out = doc(j);
        assert!(!out.svg.contains("<textPath") && out.warnings.iter().any(|w| w.contains("Justification")), "{:?}", out.warnings);
    }
}

/// Justified and Mojikumi lines whose characters a reader draws where the layout does are written
/// as before: a segment per style run, and per word on a justified line.
#[test]
fn lines_without_moved_characters_are_written_as_before() {
    let text = |d: &Document| {
        let svg = export(d, &ExportOptions::default());
        svg[svg.find("<text").unwrap()..svg.find("</text>").unwrap()].to_string()
    };
    let justified = area_doc(vec![run("aa bb cc dd ee ff", style(12.0))], 60.0, Justify::JustifyLeft);
    let mut composed = area_doc(vec![run("Latin words only", style(12.0))], 200.0, Justify::Center);
    let id = composed.layers[0].children().unwrap()[0].id;
    if let Some(NodeKind::Text(t)) = composed.node_mut(id).map(|n| &mut n.kind) {
        t.para.mojikumi = vectorcraft_doc::Mojikumi::LineEndHalf;
    }
    let open = |x: &str, anchor: &str| {
        format!(
            r##"<text transform="matrix(1 0 0 1 20 20)" x="{x}" y="12" xml:space="preserve" font-family="&apos;Source Sans 3&apos;, sans-serif" font-size="12" fill="#000000"{anchor}>"##
        )
    };
    let words =
        [("aa ", "0", "12"), ("bb ", "15.636", "12"), ("cc ", "32.448", "12"), ("dd", "46.68", "12"), ("ee ", "0", "26.4"), ("ff", "14.304", "26.4")];
    let words: String = words.iter().map(|(w, x, y)| format!(r#"<tspan x="{x}" y="{y}">{w}</tspan>"#)).collect();
    assert_eq!(text(&justified), format!("{}{words}", open("0", "")));
    let centered = format!(r#"{}<tspan x="100" y="12">Latin words only</tspan>"#, open("100", r#" text-anchor="middle""#));
    assert_eq!(text(&composed), centered);
}

/// Type scaled horizontally on a justified line is stretched to its own width, not to the
/// justification space after it, nor to the font's kerning against the letter after it when
/// the letters are spread (AV is a kerned pair).
#[test]
fn justified_lines_keep_scaled_type_at_its_width() {
    let wide = CharStyle { h_scale: 150.0, ..style(12.0) };
    for justify in [Justify::JustifyLeft, Justify::JustifyAll] {
        assert_drawn_in_place(&area_doc(vec![run("aa bb cc dd ee ff gg hh ii jj kk ll", wide.clone())], 120.0, justify));
        assert_drawn_in_place(&area_doc(vec![run("abcdefgh", wide.clone())], 200.0, justify));
    }
    assert_drawn_in_place(&area_doc(vec![run("AVAVAVAV", wide)], 200.0, Justify::JustifyAll));
}

/// On lines that aren't spread, the spacing a reader applies itself (tracking, manual kerning,
/// horizontal scale, baseline shift) puts each character where the canvas draws it.
#[test]
fn ragged_lines_keep_their_character_spacing() {
    let tracked = CharStyle { tracking: 80.0, ..style(12.0) };
    let kerned = CharStyle { kerning: Some(-40.0), ..style(12.0) };
    let wide = CharStyle { h_scale: 150.0, ..style(12.0) };
    let shifted = CharStyle { baseline_shift: 3.0, ..style(12.0) };
    for justify in [Justify::Left, Justify::Center, Justify::Right, Justify::JustifyLeft] {
        let mut runs =
            vec![run("plain ", style(12.0)), run("tracked ", tracked.clone()), run("kerned ", kerned.clone()), run("up ", shifted.clone())];
        // usvg anchors a centered or right-aligned line by its width before `textLength` stretches it.
        if matches!(justify, Justify::Left | Justify::JustifyLeft) {
            runs.push(run("wide ", wide.clone()));
        }
        runs.push(run("end", style(12.0)));
        assert_drawn_in_place(&area_doc(runs, 280.0, justify));
    }
}

/// Tracking and manual kerning in type scaled uniformly, which no `textLength` stretches, take the
/// scale in a viewer as they do on the canvas.
#[test]
fn spacing_in_uniformly_scaled_type_takes_the_scale() {
    for st in [
        CharStyle { h_scale: 200.0, v_scale: 200.0, tracking: 100.0, ..style(12.0) },
        CharStyle { h_scale: 150.0, v_scale: 150.0, kerning: Some(80.0), ..style(12.0) },
    ] {
        assert_drawn_in_place(&area_doc(vec![run("tracked wide", st)], 280.0, Justify::Left));
    }
}

/// A named setting of a type object.
type Setting = (&'static str, fn(&mut TextObject));

/// The spacing that is the layout's own on every line: whole-point advances, also ones that Scale Text
/// Attributes made another width, and Optical kerning.
const LAYOUT_SPACING: [Setting; 5] = [
    ("System Layout", |t| t.system_layout = true),
    ("Fractional Widths off", |t| t.fractional_widths = false),
    ("wider points", |t| (t.fractional_widths, t.whole_width) = (false, 1.3)),
    ("Optical kerning", |t| t.runs.iter_mut().for_each(|r| r.style.optical_kerning = true)),
    ("Optical kerning in whole points", |t| {
        t.system_layout = true;
        t.runs.iter_mut().for_each(|r| r.style.optical_kerning = true);
    }),
];

/// `d` with its only type changed by `edit`.
fn with_type(mut d: Document, edit: impl FnOnce(&mut TextObject)) -> Document {
    let id = d.layers[0].children().unwrap()[0].id;
    if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
        edit(t);
    }
    d
}

/// Whole-point advances and Optical kerning are the layout's own: a viewer sets the font's widths and
/// kerning. Live text puts each character where the canvas draws it, in lines aligned each way, in
/// type scaled horizontally and in list markers.
#[test]
fn layout_spacing_places_each_character() {
    use vectorcraft_doc::text::{NumberStyle, ParaList};
    let wide = CharStyle { h_scale: 150.0, ..style(9.0) };
    let mut docs = vec![("scaled", area_doc(vec![run("AVA To waltz", wide)], 280.0, Justify::Left))];
    for justify in [Justify::Left, Justify::Center, Justify::Right, Justify::JustifyLeft] {
        docs.push(("aligned", area_doc(vec![run("AVA To waltz, Yes ", style(9.0)), run("Tomorrow", style(8.3))], 60.0, justify)));
    }
    let list = area_doc(vec![run("alpha To\nbeta\ngamma", style(9.0))], 120.0, Justify::Left);
    docs.push((
        "list",
        with_type(list, |t| {
            t.para.list = Some(ParaList::numbered(NumberStyle::UpperRoman));
            t.para.left_indent = 18.0;
            t.para.first_line_indent = -18.0;
        }),
    ));
    for (name, edit) in LAYOUT_SPACING {
        for (kind, plain) in &docs {
            let d = with_type(plain.clone(), edit);
            let (before, after) = (canvas_glyph_positions(plain).0, canvas_glyph_positions(&d).0);
            let moved = before.iter().zip(&after).any(|((_, a, _), (_, b, _))| (*a - *b).hypot() > 0.1);
            assert!(moved, "{name}, {kind}: the setting moves characters");
            assert_drawn_in_place(&d);
        }
    }

    for tracking in [0.0, 80.0] {
        let wide = CharStyle { tracking, h_scale: 150.0, ..style(9.0) };
        let d = with_type(area_doc(vec![run("internationalization", wide)], 75.0, Justify::Left), |t| {
            t.para.hyphenate = true;
            t.fractional_widths = false;
        });
        let hyphens = canvas_glyph_positions(&d).0.iter().filter(|(text, _, _)| text == "-").count();
        assert_eq!(hyphens, 1, "tracking {tracking}: the layout adds a hyphen");
        if tracking == 0.0 {
            assert_drawn_in_place(&d);
        } else {
            assert_tracked_in_place(&d, 9.0);
        }
    }
}

/// Characters placed one by one would each draw a piece of the underline, with gaps between them: type
/// in whole points keeps its unbroken lines as outlines, with a warning. With Fewer `<tspan>` Elements,
/// whose lines are not split, it stays live, and so does type whose underlined characters a viewer
/// spaces as the layout does.
#[test]
fn underlined_type_with_layout_spacing_is_outlined() {
    let optical = run("AVA To\n", CharStyle { optical_kerning: true, ..style(9.0) });
    let underlined = CharStyle { underline: true, ..style(9.0) };
    let runs = vec![optical.clone(), run("Tomorrow", underlined.clone())];
    let out = vectorcraft_svg::export_full(&area_doc(runs, 280.0, Justify::Left), &ExportOptions::default(), None);
    assert!(out.svg.contains(">Tomorrow</tspan>") && out.warnings.is_empty(), "{:?} {}", out.warnings, out.svg);

    let runs = vec![optical, run("aa bb", underlined.clone())];
    let justified = with_type(area_doc(runs, 280.0, Justify::Left), |t| {
        let spread = vectorcraft_doc::ParaStyle { justify: Justify::JustifyAll, ..t.para.clone() };
        t.set_paragraph_styles(vec![t.para.clone(), spread]);
    });
    let out = vectorcraft_svg::export_full(&justified, &ExportOptions::default(), None);
    assert!(out.svg.contains("<text") && out.warnings.is_empty(), "{:?} {}", out.warnings, out.svg);

    let whole = LAYOUT_SPACING.into_iter().filter(|(name, _)| !name.starts_with("Optical"));
    for (name, edit) in whole {
        for (underline, strikethrough) in [(true, false), (false, true), (false, false)] {
            let st = CharStyle { underline, strikethrough, ..style(9.0) };
            let d = with_type(area_doc(vec![run("Tomorrow", st)], 280.0, Justify::Left), edit);
            for fewer_tspans in [false, true] {
                let out = vectorcraft_svg::export_full(&d, &ExportOptions { fewer_tspans, ..Default::default() }, None);
                let live = fewer_tspans || !(underline || strikethrough);
                assert_eq!((out.svg.contains("<text"), out.warnings.len()), (live, usize::from(!live)), "{name}: {:?} {}", out.warnings, out.svg);
            }
        }
    }

    // At 9 pt, the advance of o rounds up from 4.878 pt to 5 pt, leaving a gap before the tab.
    let tab = area_doc(vec![run("o\tT", underlined.clone())], 280.0, Justify::Left);
    let mut inline = area_doc(
        vec![run("i", underlined.clone()), TextRun::inline(vectorcraft_doc::InlineArt::new("Square"), style(9.0)), run("T", underlined)],
        280.0,
        Justify::Left,
    );
    let art = Node::path(
        inline.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
        vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    inline.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    for (separator, plain, first) in [("tab", tab, "o"), ("inline graphic", inline, "i")] {
        let d = with_type(plain, |t| t.fractional_widths = false);
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        let drawn = viewer_glyph_positions(&out.svg, &[]);
        assert_eq!(drawn.iter().map(|(text, _, _)| text.as_str()).collect::<Vec<_>>(), [first, "T"], "{separator}: {}", out.svg);
        assert!(out.warnings.is_empty(), "{separator}: {:?}", out.warnings);
    }

    // At 9 pt, the advance of Y rounds from 4.284 pt down to 4 pt, so the two bars only overlap.
    let stops = [0.0, 1.0].map(|at| GradientStop { opacity: 0.5, ..GradientStop::new(at, Color::BLACK) });
    let translucent = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec()))));
    for (fill, live) in [(Paint::solid(Color::BLACK), true), (translucent, false)] {
        let st = CharStyle { underline: true, fill, ..style(9.0) };
        let d = with_type(area_doc(vec![run("YY", st)], 280.0, Justify::Left), |t| t.fractional_widths = false);
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        assert_eq!(out.svg.contains("<text"), live, "{:?} {}", out.warnings, out.svg);
        assert_eq!(out.svg.matches(">Y</tspan>").count(), if live { 2 } else { 0 }, "{}", out.svg);
        assert_eq!(out.warnings.len(), usize::from(!live), "{:?}", out.warnings);
    }
}

/// Type scaled horizontally before a tab is stretched to its own width, not to the tab's gap.
#[test]
fn scaled_type_before_a_tab_keeps_its_width() {
    for h_scale in [50.0, 150.0] {
        let scaled = CharStyle { h_scale, ..style(12.0) };
        assert_drawn_in_place(&area_doc(vec![run("ab\tcd ef\tgh", scaled)], 280.0, Justify::Left));
    }
}

/// Justified Japanese lines spread between their characters (#344); live text keeps the gaps.
#[test]
fn justified_japanese_lines_keep_the_gaps_between_their_characters() {
    let text = "日本語の文章は文字と文字の間で両端を揃えます。この段落は三行になります。";
    for justify in [Justify::JustifyLeft, Justify::JustifyAll] {
        assert_drawn_in_place(&area_doc(vec![run(text, style(12.0))], 100.0, justify));
    }
}

/// Area type that Shrink Text to Fit scales down to fit its frame is written at the size the
/// canvas draws it at: sizes, tracking, manual kerning and baseline shifts, on ragged, anchored
/// and justified lines.
#[test]
fn shrunk_area_type_is_written_at_the_size_it_draws_at() {
    let tracked = CharStyle { tracking: 80.0, ..style(12.0) };
    let kerned = CharStyle { kerning: Some(-40.0), ..style(12.0) };
    let wide = CharStyle { h_scale: 150.0, ..style(12.0) };
    let shifted = CharStyle { baseline_shift: 3.0, ..style(12.0) };
    for justify in [Justify::Left, Justify::Center, Justify::JustifyLeft, Justify::JustifyAll] {
        // Tracked and kerned letters are inside words: usvg also spaces a line's last letter, which
        // moves an anchored line ending in one.
        let mut runs = vec![
            run("plain words ", style(12.0)),
            run("trac", tracked.clone()),
            run("ked ", style(12.0)),
            run("ker", kerned.clone()),
            run("ned ", style(12.0)),
            run("up ", shifted.clone()),
            run("big ", style(18.0)),
        ];
        // usvg anchors a centered line by its width before `textLength` stretches it.
        if justify != Justify::Center {
            runs.push(run("wide ", wide.clone()));
        }
        runs.push(run("and more words at the end", style(12.0)));
        let mut d = area_doc(runs, 90.0, justify);
        let id = d.layers[0].children().unwrap()[0].id;
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 40.0)) };
            t.area.fit = vectorcraft_doc::AreaFit::ShrinkText { min_percent: 10.0 };
        }
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &the_text(&d));
        assert!(!lay.overflow && lay.fit_scale < 0.8, "{justify:?}: the text is shrunk to fit ({})", lay.fit_scale);
        assert_drawn_in_place(&d);
        // Fewer `<tspan>` Elements writes the shrunk size too.
        let fewer = export(&d, &ExportOptions { fewer_tspans: true, ..Default::default() });
        let size = attr(&fewer[fewer.find("<text").unwrap()..], "font-size").unwrap();
        assert!((size - 12.0 * lay.fit_scale).abs() < 1e-3, "{justify:?}: {fewer}");
    }
}

/// Japanese composition (Mojikumi) closes up consecutive punctuation and adds a quarter em between
/// Japanese and Latin letters; live text keeps that spacing, on anchored lines too.
#[test]
fn japanese_composition_keeps_its_spacing() {
    let text = "「かっこ」、「かな」。漢字とLatinの間。";
    for justify in [Justify::Left, Justify::Center, Justify::Right] {
        let mut d = area_doc(vec![run(text, style(12.0))], 280.0, justify);
        let id = d.layers[0].children().unwrap()[0].id;
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            t.para.mojikumi = vectorcraft_doc::Mojikumi::LineEndHalf;
        }
        assert_drawn_in_place(&d);
    }
}

/// Glyph outlines of every text a usvg (with the bundled font) lays out from `svg`, in SVG
/// user space.
fn viewer_outlines(svg: &str) -> Vec<BezPath> {
    let mut db = usvg::fontdb::Database::new();
    let sans = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/SourceSans3-Regular.ttf");
    db.load_font_data(std::fs::read(sans).unwrap());
    let opt = usvg::Options { fontdb: Arc::new(db), ..Default::default() };
    let tree = usvg::Tree::from_str(svg, &opt).unwrap();
    fn walk(g: &usvg::Group, out: &mut Vec<BezPath>) {
        for n in g.children() {
            match n {
                usvg::Node::Group(g) => walk(g, out),
                usvg::Node::Text(t) => walk(t.flattened(), out),
                usvg::Node::Path(p) => {
                    let m = p.abs_transform();
                    let m = Affine::new([m.sx as f64, m.ky as f64, m.kx as f64, m.sy as f64, m.tx as f64, m.ty as f64]);
                    let mut bp = BezPath::new();
                    for s in p.data().segments() {
                        use craft_svg::tree::usvg::tiny_skia_path::PathSegment as S;
                        let pt = |q: usvg::tiny_skia_path::Point| m * Point::new(q.x as f64, q.y as f64);
                        match s {
                            S::MoveTo(a) => bp.move_to(pt(a)),
                            S::LineTo(a) => bp.line_to(pt(a)),
                            S::QuadTo(a, b) => bp.quad_to(pt(a), pt(b)),
                            S::CubicTo(a, b, c) => bp.curve_to(pt(a), pt(b), pt(c)),
                            S::Close => bp.close_path(),
                        }
                    }
                    out.push(bp);
                }
                usvg::Node::Image(_) => {}
            }
        }
    }
    let mut out = vec![];
    walk(tree.root(), &mut out);
    out
}

#[test]
fn a_viewer_draws_the_text_where_the_canvas_does() {
    // With a tab every line is placed absolutely; without one, centred and right-aligned lines are
    // anchored, and a baseline shift mid-line is undone by the next run.
    for (sep, shift) in [("	", 0.0), (" ", 3.0)] {
        let second = |fill: Color| CharStyle { fill: Paint::solid(fill), baseline_shift: shift, ..style(14.0) };
        let runs = |second: CharStyle| {
            vec![
                run("The quick brown fox jumps over the lazy dog. ", style(14.0)),
                run(&format!("Pack my box{sep}with"), second),
                run(" five dozen jugs.", style(14.0)),
            ]
        };
        for justify in [Justify::Left, Justify::Center, Justify::Right] {
            for fewer_tspans in [false, true] {
                let o = ExportOptions { fewer_tspans, ..Default::default() };
                let svg = export(&area_doc(runs(second(Color::rgb(0.8, 0.0, 0.0))), 200.0, justify), &o);
                assert!(svg.contains("fill=\"#cc0000\""), "{svg}");
                // The viewer's glyphs as black shapes, against the canvas drawing the text all black.
                let mut viewer = Document::new(300.0, 200.0);
                let l = viewer.layers[0].id;
                let outlines = viewer_outlines(&svg);
                assert!(outlines.iter().map(|b| b.elements().len()).sum::<usize>() > 200, "the viewer laid the text out");
                for bp in outlines {
                    let ap = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                    let n = Node::path(viewer.alloc_id(), PathData::from_bezpath(&bp), ap);
                    viewer.insert(Some(l), usize::MAX, n).unwrap();
                }
                let canvas = area_doc(runs(second(Color::BLACK)), 200.0, justify);
                assert_similar(&render_artboard(&canvas), &render_artboard(&viewer), 40.0, 0.01);
            }
        }
    }
}

#[test]
fn paragraphs_aligned_differently_keep_their_alignment() {
    let mut t = TextObject::point(Point::new(20.0, 20.0), "Left words here\nCentred line\nRight line", style(14.0));
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 160.0)) };
    let para = |j| vectorcraft_doc::ParaStyle { justify: j, ..Default::default() };
    t.set_paragraph_styles(vec![para(Justify::Left), para(Justify::Center), para(Justify::Right)]);
    let mut d = Document::new(300.0, 200.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    for fewer_tspans in [false, true] {
        let svg = export(&d, &ExportOptions { fewer_tspans, ..Default::default() });
        // Each anchored line carries its own anchor (the <text> has none).
        assert!(svg.contains("text-anchor=\"middle\"") && svg.contains("text-anchor=\"end\""), "{svg}");
        assert!(!svg.contains("<text text-anchor"), "{svg}");
        // A viewer draws each line where the canvas does.
        let mut viewer = Document::new(300.0, 200.0);
        let vl = viewer.layers[0].id;
        for bp in viewer_outlines(&svg) {
            let ap = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let n = Node::path(viewer.alloc_id(), PathData::from_bezpath(&bp), ap);
            viewer.insert(Some(vl), usize::MAX, n).unwrap();
        }
        assert_similar(&render_artboard(&d), &render_artboard(&viewer), 40.0, 0.01);
        // Read back: one paragraph per line, each with its alignment, drawn where it was.
        let back = vectorcraft_svg::import(&svg).unwrap();
        let text =
            back.layers[0].children().unwrap().iter().find_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.clone()) } else { None }).unwrap();
        let js: Vec<Justify> = text.paragraph_styles().iter().map(|p| p.justify).collect();
        assert_eq!(js, [Justify::Left, Justify::Center, Justify::Right], "{svg}");
        assert_similar(&render_artboard(&d), &render_artboard(&back), 40.0, 0.01);
    }
}

/// With Kurikaeshi Moji Shori on, live type writes a repeat mark that starts a line as the
/// character it is drawn as and places the text after it anew, with and without embedded fonts; a
/// mark inside a line stays.
#[test]
fn a_repeat_mark_at_a_line_start_is_written_as_the_character_it_draws() {
    use vectorcraft_text::test_fonts::{RARE_REPEAT_MARK_FAMILY, rare_repeat_mark_font};
    vectorcraft_text::FontDb::global().add_font(rare_repeat_mark_font().unwrap());
    let st = CharStyle { font_family: RARE_REPEAT_MARK_FAMILY.into(), ..style(12.0) };
    for on in [false, true] {
        let mut t = TextObject::point(Point::new(20.0, 40.0), "龘\u{2028}々龘龘々", st.clone());
        t.para.kurikaeshi_moji_shori = on;
        let mut d = Document::new(300.0, 200.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        for embed_fonts in [false, true] {
            let svg = export(&d, &ExportOptions { embed_fonts, ..Default::default() });
            if !on {
                assert!(svg.contains(">々龘龘々<"), "{svg}");
                continue;
            }
            // The drawn character takes the mark's width on the canvas, so the text after it is
            // placed where the canvas draws it.
            let rest = svg.find(">龘龘々<").unwrap_or_else(|| panic!("{svg}"));
            let tag = &svg[svg[..rest].rfind('<').unwrap_or(0)..rest];
            assert!(tag.contains(" x=\""), "{tag}: {svg}");
            assert_eq!(svg.matches('々').count(), 1, "only the mark inside the line stays: {svg}");
        }
    }
}

/// Kurikaeshi Moji Shori in horizontally scaled type: the character a repeat mark is drawn as is
/// stretched (`textLength`) to the width the canvas draws that character at, not to the mark's
/// advance, so a reader does not distort it when the two characters' widths differ.
#[test]
fn a_drawn_repeat_mark_in_scaled_type_keeps_the_width_of_its_character() {
    use vectorcraft_text::test_fonts::{RARE_REPEAT_MARK_FAMILY, rare_repeat_mark_font};
    vectorcraft_text::FontDb::global().add_font(rare_repeat_mark_font().unwrap());
    // The test font draws 龘 and 々 with glyphs of different widths.
    for rotation in [0.0, 30.0] {
        let st = CharStyle { font_family: RARE_REPEAT_MARK_FAMILY.into(), h_scale: 50.0, rotation, ..style(12.0) };
        let mut t = TextObject::point(Point::new(20.0, 40.0), "龘\u{2028}々", st);
        t.para.kurikaeshi_moji_shori = true;
        let mut d = Document::new(300.0, 200.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let svg = export(&d, &ExportOptions::default());
        // The textLength of each `<tspan>` that holds 龘 alone: the one on the first line and the one
        // the mark is drawn as on the second.
        let lengths: Vec<&str> = svg
            .match_indices(">龘<")
            .map(|(at, _)| {
                let tag = &svg[svg[..at].rfind('<').unwrap_or(0)..at];
                let from = tag.find("textLength=\"").unwrap_or_else(|| panic!("{tag}: {svg}")) + "textLength=\"".len();
                &tag[from..from + tag[from..].find('"').unwrap_or(0)]
            })
            .collect();
        assert_eq!(lengths.len(), 2, "{svg}");
        assert_eq!(lengths[0], lengths[1], "{svg}");
    }
}

/// Kurikaeshi Moji Shori: a `<textPath>` cannot draw a character in another character's width, so
/// type on a path whose threaded frame starts with a repeat mark drawn as the character it repeats
/// is outlined, with a warning; with the setting off it stays live text.
#[test]
fn a_repeat_mark_starting_a_frame_on_a_path_is_outlined() {
    use vectorcraft_text::test_fonts::{RARE_REPEAT_MARK_FAMILY, rare_repeat_mark_font};
    vectorcraft_text::FontDb::global().add_font(rare_repeat_mark_font().unwrap());
    let st = CharStyle { font_family: RARE_REPEAT_MARK_FAMILY.into(), ..style(12.0) };
    let mut line = BezPath::new();
    line.move_to((20.0, 40.0));
    line.line_to((280.0, 40.0));
    for on in [false, true] {
        let mut t = TextObject::point(Point::ZERO, "々龘々", st.clone());
        t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
        t.para.kurikaeshi_moji_shori = on;
        t.first_para_continues = true;
        t.first_para_lead = Some('龘');
        let mut d = Document::new(300.0, 200.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let out = vectorcraft_svg::export_full(&d, &ExportOptions::default(), None);
        let warned = out.warnings.iter().any(|w| w.contains("repeat mark"));
        if on {
            assert!(!out.svg.contains("<textPath") && warned, "{:?}: {}", out.warnings, out.svg);
        } else {
            assert!(out.svg.contains(">々龘々<") && !warned, "{:?}: {}", out.warnings, out.svg);
        }
    }
}

/// A line that ends at a soft hyphen, in a font that draws U+00AD with its tatweel's glyph and has no
/// printable hyphen, is written as outlines.
#[test]
fn a_line_break_hyphen_with_the_tatweels_glyph_is_written_as_outlines() {
    let family = "Svg Broken Tatweel Dash";
    let text = "internation\u{ad}alization";
    let db = vectorcraft_text::FontDb::global();
    db.add_font(vectorcraft_text::test_fonts::one_glyph_font(family, "SvgBrokenTatweelDash-Regular", &format!("{text}\u{640}")).unwrap());
    let st = CharStyle { font_family: family.into(), size: 20.0, ..style(20.0) };
    let mut t = TextObject::point(Point::new(20.0, 20.0), text, st);
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 105.0, 160.0)) };
    let lay = vectorcraft_text::layout(db, &t);
    assert!(lay.glyphs.iter().any(|g| g.len == 0 && g.gid != 0), "the line ends in a drawn hyphen");
    let mut d = Document::new(300.0, 200.0);
    let node = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    d.insert(Some(d.layers[0].id), 0, node).unwrap();
    let (svg, warnings) = vectorcraft_svg::export_with_report(&d, &ExportOptions::default());
    assert!(warnings.iter().any(|w| w.contains("a hyphen without a printable character")), "{warnings:?}");
    assert!(svg.contains("<path") && !svg.contains("<text"), "{svg}");
}

#[test]
fn live_unicode_hyphens_read_back_like_literal_dashes() {
    let family = "Svg Word Dash";
    let db = vectorcraft_text::FontDb::global();
    db.add_font(vectorcraft_text::test_fonts::limited_font(family, "SvgWordDash-Regular", "internatolz \u{2010}").unwrap());
    let st = CharStyle { font_family: family.into(), size: 20.0, ..style(20.0) };
    let mut t = TextObject::point(Point::new(20.0, 20.0), "internationalization", st);
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 105.0, 160.0)) };
    t.para.hyphenate = true;
    let mut d = Document::new(300.0, 200.0);
    let node = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t.clone())));
    d.insert(Some(d.layers[0].id), 0, node).unwrap();
    let lay = vectorcraft_text::layout(db, &t);
    assert!(lay.glyphs.iter().any(|g| g.len == 0));
    let svg = export(&d, &ExportOptions { embed_fonts: true, ..ExportOptions::default() });
    assert!(svg.contains('\u{2010}'), "{svg}");
    let data = svg.split("base64,").nth(1).unwrap().split(')').next().unwrap();
    let font = vectorcraft_testkit::format::base64_decode(data).unwrap();
    let cmap = skrifa::FontRef::new(&font).unwrap().cmap().unwrap();
    assert!(cmap.map_codepoint('\u{2010}').is_some(), "the embedded subset covers the drawn hyphen");
    let dashed = svg.replace('\u{2010}', "-");
    let expected = only_text(&vectorcraft_svg::import(&dashed).unwrap()).plain_text().replace('-', "\u{2010}");
    assert!(expected.contains('\u{2010}') && expected.contains('\n'), "{expected}");
    assert_eq!(only_text(&vectorcraft_svg::import(&svg).unwrap()).plain_text(), expected);
}
