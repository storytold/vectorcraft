//! The PostScript reader: each operator family on a small program, files the EPS writer made,
//! the preview fallback and refused files.

use std::sync::Arc;

use craft_geom::{Point, Rect};
use vectorcraft_color::{Color, GradientKind, Paint};
use vectorcraft_doc::{AppearanceItem, ColorMode, Document, LineCap, LineJoin, Node, NodeKind};

use crate::import::ai::{SWATCH_NAMES_SHORTENED, short_swatch_name};
use crate::import::data::{max_data, measured, with_data_limit};
use crate::import::graphics::{GState, Out, tilings_compared};
use crate::import::interp::{Interp, max_ops, with_ops_limit};
use crate::import::obj::Obj;
use crate::import::testing::FINISHED;
use crate::import::tests_illustrator::NAMED_PROLOG;
use crate::import::{Dsc, import};
use crate::{EpsOptions, Level, Preview, Raster};

/// `body` as an EPS file with a 100 × 100 pt bounding box.
pub(super) fn eps(body: &str) -> Vec<u8> {
    format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{body}\nshowpage\n%%EOF\n").into_bytes()
}

pub(super) fn read(body: &str) -> crate::Imported {
    import(&eps(body)).unwrap()
}

#[test]
fn postscript_roll_negative_count_is_refused() {
    let err = import(&eps("-1 1 roll")).unwrap_err();
    assert!(err.contains("rangecheck") && err.contains("count"));
}

#[test]
fn postscript_putinterval_negative_index_is_refused() {
    let err = import(&eps("(abcd) -1 (x) putinterval pop")).unwrap_err();
    assert!(err.contains("rangecheck") && err.contains("count"));
}

#[test]
fn postscript_negative_string_count_is_refused() {
    let err = import(&eps("-1 string pop")).unwrap_err();
    assert!(err.contains("rangecheck") && err.contains("count"));
}

#[test]
fn postscript_negative_repeat_count_is_refused() {
    let err = import(&eps("-1 { } repeat pop")).unwrap_err();
    assert!(err.contains("rangecheck"));
}

#[test]
fn postscript_put_negative_index_is_refused() {
    let err = import(&eps("/a [0] def a -1 1 put pop")).unwrap_err();
    assert!(err.contains("rangecheck") && err.contains("index"));
}

#[test]
fn postscript_negative_packedarray_count_is_refused() {
    let err = import(&eps("-1 packedarray pop")).unwrap_err();
    assert!(err.contains("rangecheck") && err.contains("count"));
}

#[test]
fn postscript_get_negative_index_is_refused() {
    let err = import(&eps("/a [0] def a -1 get pop")).unwrap_err();
    assert!(err.contains("rangecheck") && err.contains("index"));
}

#[test]
fn postscript_negative_dict_count_is_refused() {
    let err = import(&eps("-1 dict pop")).unwrap_err();
    assert!(err.contains("rangecheck") && err.contains("count"));
}

#[test]
fn postscript_negative_array_count_is_refused() {
    let err = import(&eps("-1 array pop")).unwrap_err();
    assert!(err.contains("rangecheck") && err.contains("count"));
}

#[test]
fn postscript_index_negative_count_is_refused() {
    let err = import(&eps("1 -1 index pop")).unwrap_err();
    assert!(err.contains("rangecheck") && err.contains("count"));
}

#[test]
fn postscript_getinterval_negative_count_is_refused() {
    let err = import(&eps("(a) 1 -1 getinterval pop")).unwrap_err();
    assert!(err.contains("rangecheck") && err.contains("count"));
}

#[test]
fn postscript_getinterval_negative_at_is_refused() {
    let err = import(&eps("(a) -1 1 getinterval pop")).unwrap_err();
    assert!(err.contains("rangecheck") && err.contains("count"));
}

#[test]
fn postscript_copy_negative_count_is_refused() {
    let err = import(&eps("1 -1 copy pop")).unwrap_err();
    assert!(err.contains("rangecheck"));
}

#[test]
fn postscript_srand_non_integer_operand_is_refused() {
    let err = import(&eps("1.5 srand")).unwrap_err();
    assert!(err.contains("typecheck") && err.contains("srand"));
}

#[test]
fn postscript_roll_non_integer_count_is_refused() {
    let err = import(&eps("1.5 1 roll")).unwrap_err();
    assert!(err.contains("typecheck"));
}

#[test]
fn postscript_roll_non_integer_displacement_is_refused() {
    let err = import(&eps("1 1.5 roll")).unwrap_err();
    assert!(err.contains("typecheck"));
}

#[test]
fn postscript_repeat_non_procedure_operand_is_refused() {
    let err = import(&eps("1 1 repeat")).unwrap_err();
    assert!(err.contains("typecheck") && err.contains("repeat"));
}

#[test]
fn postscript_repeat_non_integer_count_is_refused() {
    let err = import(&eps("1.5 { pop } repeat")).unwrap_err();
    assert!(err.contains("typecheck"));
}

#[test]
fn postscript_mod_non_integer_operand_is_refused() {
    let err = import(&eps("1.5 2 mod")).unwrap_err();
    assert!(err.contains("typecheck") && err.contains("mod"));
}

#[test]
fn postscript_loop_non_procedure_operand_is_refused() {
    let err = import(&eps("1 loop")).unwrap_err();
    assert!(err.contains("typecheck") && err.contains("loop"));
}

#[test]
fn postscript_index_non_integer_count_is_refused() {
    let err = import(&eps("1 1.5 index pop")).unwrap_err();
    assert!(err.contains("typecheck"));
}

#[test]
fn postscript_ifelse_non_procedure_branch_is_refused() {
    let err = import(&eps("true { pop } 1 ifelse")).unwrap_err();
    assert!(err.contains("typecheck") && err.contains("ifelse"));
}

#[test]
fn postscript_ifelse_non_boolean_condition_is_refused() {
    let err = import(&eps("1 { pop } { pop } ifelse")).unwrap_err();
    assert!(err.contains("typecheck") && err.contains("ifelse"));
}

#[test]
fn postscript_if_non_procedure_body_is_refused() {
    let err = import(&eps("true 1 if")).unwrap_err();
    assert!(err.contains("typecheck") && err.contains("if"));
}

#[test]
fn postscript_if_non_boolean_condition_is_refused() {
    let err = import(&eps("1 { pop } if")).unwrap_err();
    assert!(err.contains("typecheck") && err.contains("if"));
}

#[test]
fn postscript_idiv_non_integer_operand_is_refused() {
    let err = import(&eps("1.5 2 idiv")).unwrap_err();
    assert!(err.contains("typecheck") && err.contains("idiv"));
}

#[test]
fn postscript_for_non_procedure_operand_is_refused() {
    let err = import(&eps("1 1 10 1 for")).unwrap_err();
    assert!(err.contains("typecheck") && err.contains("for"));
}

#[test]
fn postscript_copy_non_integer_operand_count_is_refused() {
    let err = import(&eps("1 1.5 copy pop")).unwrap_err();
    assert!(err.contains("typecheck") && err.contains("copy"));
}

/// #1714: arrays and dictionaries a program links into themselves or each other are freed with
/// the interpreter, also the ones it no longer reaches and when it stops on an error.
#[test]
fn arrays_and_dictionaries_holding_themselves_are_freed() {
    // The arrays still alive once a program's interpreter has released what it made: the ones
    // the interpreter itself holds, the same for every program here.
    let left = |program: &str| {
        let _ = import(&eps(program));
        crate::import::obj::ARRAYS_LEFT.with(std::cell::Cell::get)
    };
    let plain = left("/a 1 array def /b 1 array def a 0 b put");
    let cycles = "/a 1 array def a 0 a put         /b 1 array def /c 1 array def b 0 c put c 0 b put         /d 1 dict def /e 1 array def d /e e put e 0 d put         1 array dup 0 1 index put pop         /a null def /b null def";
    for program in [cycles.to_string(), format!("{cycles} 1 0 div"), format!("{cycles} /p {{ p }} def")] {
        assert_eq!(left(&program), plain, "{program}");
    }
}

/// Whether PNG `png` stores its pixels at the fastest level a zlib header names (RFC 1950 §2.2,
/// FLEVEL 0).
pub(super) fn fastest_png(png: &[u8]) -> bool {
    let mut at = 8;
    while let (Some(len), Some(kind)) = (png.get(at..at + 4), png.get(at + 4..at + 8)) {
        if kind == b"IDAT" {
            return png.get(at + 9).is_some_and(|flg| flg >> 6 == 0);
        }
        at += 12 + u32::from_be_bytes(len.try_into().unwrap()) as usize;
    }
    panic!("a PNG with image data: {png:?}");
}

/// The objects of the document's layer.
pub(super) fn objects(d: &Document) -> Vec<Arc<Node>> {
    d.layers[0].children().unwrap().clone()
}

/// Every object, down through groups, in order.
pub(super) fn all(d: &Document) -> Vec<Arc<Node>> {
    fn walk(n: &Arc<Node>, out: &mut Vec<Arc<Node>>) {
        out.push(n.clone());
        for c in n.children().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut out = vec![];
    for n in objects(d) {
        walk(&n, &mut out);
    }
    out
}

/// A clip repeated at once with nothing drawn in it is an open path that nothing paints, which the
/// writer holds that way. Two clips to one path in any other case clip.
#[test]
fn a_repeated_clip_is_an_unpainted_path_only_when_nothing_is_between() {
    const PATH: &str = "newpath 10 10 moveto 50 10 lineto 50 50 lineto";
    const DRAW: &str = "newpath 0 0 60 60 rectfill";
    let clip_groups = |body: &str| {
        let clips = |n: &&Arc<Node>| matches!(n.kind, NodeKind::Group { clip: true, .. });
        all(&read(body).document).iter().filter(clips).count()
    };
    let unpainted = read(&format!("gsave {PATH} clip {PATH} clip grestore"));
    let [path] = &objects(&unpainted.document)[..] else { panic!("one object") };
    let NodeKind::Path { path: held, .. } = &path.kind else { panic!("a path") };
    assert!(!held.subpaths[0].closed && held.subpaths[0].anchors.len() == 3 && path.appearance.items.is_empty());
    // So it is when an open `save` keeps the state the `grestore` goes back to.
    let kept = read(&format!("save {PATH} clip {PATH} clip grestore restore"));
    let [path] = &objects(&kept.document)[..] else { panic!("one object") };
    assert!(matches!(path.kind, NodeKind::Path { .. }) && path.appearance.items.is_empty());
    // A state saved and restored inside the clips does not end them: they hold what is drawn next.
    let nested = read(&format!("gsave {PATH} clip {PATH} clip newpath gsave 1 setlinewidth grestore {DRAW} grestore"));
    let unpainted = |n: &Arc<Node>| matches!(n.kind, NodeKind::Path { clipping: false, .. }) && n.appearance.items.is_empty();
    assert!(!all(&nested.document).iter().any(unpainted));
    // The first clip is no longer in force.
    for undone in ["save SET restore", "SET initclip", "clipsave SET cliprestore", "gsave gsave SET grestoreall"] {
        let first = undone.replace("SET", &format!("{PATH} clip newpath"));
        assert_eq!(clip_groups(&format!("{first} {PATH} clip {DRAW}")), 1, "{undone}");
    }
    // The even-odd clip can leave out areas the first one has.
    assert_eq!(clip_groups(&format!("{PATH} clip {PATH} eoclip {DRAW}")), 2);
    assert_eq!(clip_groups(&format!("{PATH} clip {PATH} clip {DRAW}")), 1, "both clip to one area");
}

pub(super) fn fill(n: &Node) -> Option<&Paint> {
    n.appearance.items.iter().find_map(|i| match i {
        AppearanceItem::Fill(f) => Some(&f.paint),
        _ => None,
    })
}

pub(super) fn stroke(n: &Node) -> Option<&vectorcraft_doc::StrokeLayer> {
    n.appearance.items.iter().find_map(|i| match i {
        AppearanceItem::Stroke(s) => Some(s),
        _ => None,
    })
}

pub(super) fn bounds(n: &Node) -> Rect {
    n.geometric_bounds().unwrap()
}

pub(super) fn near(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(x, y)| (x - y).abs() < 0.05)
}

#[test]
fn paths_fill_and_stroke_in_document_space() {
    let r = read("newpath 10 20 moveto 60 20 lineto 60 70 lineto closepath 1 0 0 setrgbcolor fill");
    let n = &objects(&r.document)[0];
    // PostScript's y goes up from the bottom of the bounding box.
    assert!(near(bounds(n), Rect::new(10.0, 30.0, 60.0, 80.0)), "{:?}", bounds(n));
    assert_eq!(fill(n), Some(&Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    // Curves and arcs.
    let r = read("0 0 moveto 0 50 50 50 50 0 curveto stroke 50 50 20 0 360 arc fill");
    let o = objects(&r.document);
    assert_eq!(o.len(), 2);
    assert!(stroke(&o[0]).is_some() && fill(&o[0]).is_none());
    assert!(near(bounds(&o[1]), Rect::new(30.0, 30.0, 70.0, 70.0)), "{:?}", bounds(&o[1]));
    // Relative operators, rectangles.
    let r = read("10 10 moveto 20 0 rlineto 0 20 rlineto closepath fill 5 5 10 10 rectfill 0 0 4 4 rectstroke");
    let o = objects(&r.document);
    assert!(near(bounds(&o[0]), Rect::new(10.0, 70.0, 30.0, 90.0)));
    assert!(near(bounds(&o[1]), Rect::new(5.0, 85.0, 15.0, 95.0)));
    assert!(stroke(&o[2]).is_some());
}

/// Each `closepath` adds an element to the path, so on a path that holds `MAX_PATH` (1,048,576)
/// elements it stops the reading with the same error as `lineto`, run from a procedure or from an
/// encoded user path.
#[test]
fn closepath_stops_at_the_path_limit() {
    for body in [
        // A moveto and 1,100,000 closepaths.
        "newpath 0 0 moveto 1100000 { closepath } repeat",
        // An encoded user path: setbbox and moveto, then 4,750 pairs of a repeat count of 223 (the
        // byte 255) and closepath (10), 1,059,250 closepaths.
        "/s 9502 string def s 0 0 put s 1 1 put 2 2 9500 { dup s exch 255 put 1 add s exch 10 put } for \
         newpath [ [0 0 10 10 0 0] s ] uappend",
    ] {
        // The square drawn before the error stays, and the one after it is left out.
        let r = read(&format!("0 0 10 10 rectfill {body} 20 20 10 10 rectfill"));
        assert_eq!(objects(&r.document).len(), 1, "{body}: {:?}", r.warnings);
        assert!(r.warnings[0].contains("a path has too many points"), "{body}: {:?}", r.warnings);
    }
}

/// The page's long ink names are shortened as those of the editing data are, so that the two name
/// the same swatch, and inks whose names start alike stay apart.
#[test]
fn long_ink_names_are_shortened_with_a_warning() {
    let long = |end: &str| format!("{}{end}", "x".repeat(1024));
    let ink = |end: &str| format!("[/Separation ({}) /DeviceCMYK {{0 0 0}}] setcolorspace 1 setcolor 0 0 9 9 rectfill ", long(end));
    let r = read(&(ink("a") + &ink("b")));
    let short = ["a", "b"].map(|end| short_swatch_name(&long(end)).unwrap());
    assert_ne!(short[0], short[1]);
    let links: Vec<String> = objects(&r.document)
        .iter()
        .map(|n| match fill(n) {
            Some(Paint::Solid { swatch: Some(name), .. }) => name.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(links, short);
    for name in &short {
        assert!(r.document.swatch(name).is_some_and(|s| s.spot), "{name}");
    }
    assert_eq!(r.warnings, [SWATCH_NAMES_SHORTENED]);
}

/// Shortening a long ink name counts its bytes toward the operation budget each time its color space
/// is selected, whatever number of inks the space has and whether a name or a string gives it. A
/// space with too many inks is refused before their names are read.
#[test]
fn selecting_a_space_with_a_long_ink_name_runs_out_of_the_budget() {
    // A name of 4 MiB counts for 16,384 operations: 100 of them go past the limit, one does not.
    let select = |inks: &str, times: u32| {
        let space = format!("/s 4194304 string def /n s cvn def /cs [{inks} /DeviceGray {{0}}] def");
        with_ops_limit(200_000, || read(&format!("0 0 10 10 rectfill {space} {times} {{ cs setcolorspace }} repeat"))).warnings
    };
    for inks in ["/DeviceN [n /Other]", "/DeviceN [/Other n]", "/DeviceN [s /Other]", "/Separation n", "/Separation s"] {
        let too_long = |times: u32| select(inks, times).iter().any(|w| w.contains("the program runs too long"));
        assert_eq!([too_long(1), too_long(100)], [false, true], "{inks}");
    }
    let too_many = select(&format!("/DeviceN [{}]", "s ".repeat(33)), 1);
    assert!(too_many.iter().any(|w| w.contains("limitcheck") && w.contains("DeviceN")), "{too_many:?}");
}

#[test]
fn colours_in_every_model() {
    let r = read(
        "0 0 10 10 rectfill 0.25 setgray 0 0 10 10 rectfill 0 1 0 0 setcmykcolor 0 0 10 10 rectfill 0 1 1 sethsbcolor 0 0 10 10 rectfill \
         [/Separation (Gold) /DeviceCMYK {dup 0 exch 0.5 mul 0} bind] setcolorspace 0.5 setcolor 0 0 10 10 rectfill \
         /DeviceRGB setcolorspace 0 0 1 setcolor 0 0 10 10 rectfill \
         [/Indexed /DeviceRGB 1 <ff0000 00ff00>] setcolorspace 1 setcolor 0 0 10 10 rectfill",
    );
    let fills: Vec<Paint> = objects(&r.document).iter().map(|n| fill(n).unwrap().clone()).collect();
    // The initial colour is black; grey is ink coverage in the document.
    assert_eq!(fills[0], Paint::solid(Color::gray(1.0)));
    assert_eq!(fills[1], Paint::solid(Color::gray(0.75)));
    assert_eq!(fills[2], Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)));
    let [r0, g0, b0] = fills[3].color().unwrap().to_rgb();
    assert!(r0 > 0.99 && g0 < 0.01 && b0 < 0.01);
    // A spot ink links to its spot swatch at the tint.
    let Paint::Solid { swatch: Some(name), tint, .. } = &fills[4] else { panic!("{:?}", fills[4]) };
    assert_eq!((name.as_str(), *tint), ("Gold", 0.5));
    let gold = r.document.swatch("Gold").unwrap();
    assert!(gold.spot && gold.paint.color() == Some(Color::cmyk(1.0, 0.0, 0.5, 0.0)), "{gold:?}");
    assert_eq!(fills[5], Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    assert_eq!(fills[6], Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
    // Mostly CMYK art opens in CMYK.
    let r = read("0 0 0 1 setcmykcolor 0 0 5 5 rectfill 1 0 0 0 setcmykcolor 0 0 5 5 rectfill");
    assert_eq!(r.document.color_mode, ColorMode::Cmyk);
    assert_eq!(read("1 0 0 setrgbcolor 0 0 5 5 rectfill").document.color_mode, ColorMode::Rgb);
}

#[test]
fn gsave_and_grestore_bring_the_state_back() {
    let r = read("gsave 1 0 0 setrgbcolor 5 setlinewidth 50 50 translate 0 0 10 10 rectfill grestore 0 0 10 10 rectfill");
    let o = objects(&r.document);
    assert_eq!(fill(&o[0]), Some(&Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    assert!(near(bounds(&o[0]), Rect::new(50.0, 40.0, 60.0, 50.0)));
    assert_eq!(fill(&o[1]), Some(&Paint::solid(Color::gray(1.0))));
    assert!(near(bounds(&o[1]), Rect::new(0.0, 90.0, 10.0, 100.0)));
    // save/restore too.
    let o = objects(&read("save 0.5 setgray restore 0 0 1 1 rectfill").document);
    assert_eq!(fill(&o[0]), Some(&Paint::solid(Color::gray(1.0))));
}

#[test]
fn transforms_concat() {
    let r = read("[2 0 0 2 10 10] concat 0 0 10 10 rectfill 90 rotate 0 0 5 5 rectfill");
    let o = objects(&r.document);
    assert!(near(bounds(&o[0]), Rect::new(10.0, 70.0, 30.0, 90.0)), "{:?}", bounds(&o[0]));
    // Rotated a quarter turn about (10, 10), scaled 2: x goes up, y to the left.
    assert!(near(bounds(&o[1]), Rect::new(0.0, 80.0, 10.0, 90.0)), "{:?}", bounds(&o[1]));
    let r = read("10 20 translate 2 3 scale 0 0 10 10 rectfill");
    assert!(near(bounds(&objects(&r.document)[0]), Rect::new(10.0, 50.0, 30.0, 80.0)));
    // Matrix operators: transform and itransform.
    let r = read("2 2 scale 3 4 transform itransform translate 0 0 1 1 rectfill");
    assert!(near(bounds(&objects(&r.document)[0]), Rect::new(6.0, 90.0, 8.0, 92.0)), "{:?}", bounds(&objects(&r.document)[0]));
}

#[test]
fn line_state_reaches_the_stroke() {
    let r = read("2 setlinewidth 1 setlinecap 2 setlinejoin 4 setmiterlimit [3 1] 0.5 setdash 2 2 scale 0 0 moveto 10 0 lineto stroke");
    let n = &objects(&r.document)[0];
    let st = stroke(n).unwrap();
    // The width and dashes grow with the transform.
    assert_eq!((st.width, st.cap, st.join, st.miter_limit), (4.0, LineCap::Round, LineJoin::Bevel, 4.0));
    let dash = st.dash.as_ref().unwrap();
    assert_eq!((dash.pattern.clone(), dash.offset), (vec![6.0, 2.0], 1.0));
    // A zero-width line is a hairline.
    assert!(stroke(&objects(&read("0 setlinewidth 0 0 moveto 9 9 lineto stroke").document)[0]).unwrap().width > 0.0);
}

/// Whether the area `n` fills holds `(x, y)`.
fn filled_at(n: &Node, x: f64, y: f64) -> bool {
    kurbo::Shape::winding(&n.path_data().unwrap().to_bezpath(), Point::new(x, y)) != 0
}

/// Under a transform that stretches, a straight line with butt caps along one of its axes stays a
/// stroke: as wide as the transform stretches what is across it, with dashes as long as it
/// stretches what is along it.
#[test]
fn a_straight_line_under_a_stretch_takes_the_weight_across_it() {
    let r = read(
        "2 setlinewidth [3 1] 1 setdash 4 1 scale 10 10 moveto 10 90 lineto 15 10 moveto 15 90 lineto stroke \
         5 50 moveto 20 50 lineto stroke",
    );
    let o = objects(&r.document);
    let found: Vec<_> = o.iter().map(|n| stroke(n).map(|st| (st.width, st.dash.clone().unwrap()))).collect();
    let [Some((down, down_dash)), Some((level, level_dash))] = &found[..] else { panic!("two strokes: {found:?}") };
    assert!((down - 8.0).abs() < 1e-9 && (level - 2.0).abs() < 1e-9, "{down} {level}");
    let close = |d: &vectorcraft_doc::Dash, want: [f64; 3]| {
        d.pattern.len() == 2 && [d.pattern[0], d.pattern[1], d.offset].iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-9)
    };
    assert!(close(down_dash, [3.0, 1.0, 1.0]) && close(level_dash, [12.0, 4.0, 4.0]), "{down_dash:?} {level_dash:?}");
    // So does one of several segments that go on in one direction, dashes over its points included.
    let r = read("2 setlinewidth [3 1] 1 setdash 4 1 scale 10 10 moveto 10 40 lineto 10 40 lineto 10 90 lineto stroke");
    let o = objects(&r.document);
    let st = stroke(&o[0]).unwrap();
    assert!((st.width - 8.0).abs() < 1e-9 && close(st.dash.as_ref().unwrap(), [3.0, 1.0, 1.0]), "{st:?}");
    // One that turns back has a round join at its tip, 1 pt past it and 4 pt to each side.
    let r = read("2 setlinewidth 1 setlinejoin 4 1 scale 10 10 moveto 10 90 lineto 10 40 lineto stroke");
    let line = &objects(&r.document)[0];
    assert!(stroke(line).is_none() && near(bounds(line), Rect::new(36.0, 9.0, 44.0, 90.0)), "{line:?}");
    // The matrix of `ustroke` applies to the line alone.
    let r = read("2 setlinewidth { 20 20 80 80 setbbox 50 20 moveto 50 80 lineto } [4 0 0 1 0 0] ustroke");
    let n = &objects(&r.document)[0];
    assert!((stroke(n).unwrap().width - 8.0).abs() < 1e-9 && near(bounds(n), Rect::new(50.0, 20.0, 50.0, 80.0)), "{n:?}");
}

/// Under a transform that stretches, a line no stroke of one weight draws comes in as its outline,
/// filled with its color, and the fill under it stays an object of its own.
#[test]
fn a_line_under_a_stretch_comes_in_as_its_outline() {
    let r = read(
        "2 setlinewidth 4 1 scale 5 20 moveto 20 20 lineto 20 80 lineto 5 80 lineto closepath \
         gsave 0 0 1 setrgbcolor fill grestore 1 0 0 setrgbcolor stroke",
    );
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let o = objects(&r.document);
    let [inside, line] = &o[..] else { panic!("a fill and an outline: {o:?}") };
    assert!(near(bounds(inside), Rect::new(20.0, 20.0, 80.0, 80.0)), "{:?}", bounds(inside));
    assert!(stroke(line).is_none() && fill(line) == Some(&Paint::solid(Color::rgb(1.0, 0.0, 0.0))), "{line:?}");
    // 4 pt either side of the upright edges, 1 pt either side of the level ones.
    assert!(near(bounds(line), Rect::new(16.0, 19.0, 84.0, 81.0)), "{:?}", bounds(line));
    assert!(filled_at(line, 23.5, 50.0) && !filled_at(line, 24.5, 50.0), "the upright edge");
    assert!(filled_at(line, 50.0, 20.5) && !filled_at(line, 50.0, 21.5), "the level edge");
    // Caps and dashes stretch too: dashes 20 pt long and 20 pt apart, each with a cap of 4 pt.
    let r = read("2 setlinewidth 2 setlinecap [5 5] 0 setdash 4 1 scale 5 50 moveto 20 50 lineto stroke");
    let line = &objects(&r.document)[0];
    assert!(stroke(line).is_none() && near(bounds(line), Rect::new(16.0, 49.0, 84.0, 51.0)), "{:?}", bounds(line));
    assert!(filled_at(line, 43.5, 50.0) && !filled_at(line, 50.0, 50.0) && filled_at(line, 56.5, 50.0));
    // A slant cuts the ends of a line at an angle: 1 pt further along at its top edge.
    let r = read("2 setlinewidth [1 0 1 1 0 0] concat 0 50 moveto 20 50 lineto stroke");
    let line = &objects(&r.document)[0];
    assert!(stroke(line).is_none() && near(bounds(line), Rect::new(49.0, 49.0, 71.0, 51.0)), "{:?}", bounds(line));
}

/// A line stays a stroke of the mean weight where the transform turns, mirrors and scales it alike
/// in every direction, or so nearly that its edges are where the outline's would be. A line of zero
/// width is a hairline under any transform.
#[test]
fn a_line_stays_a_stroke_without_a_visible_stretch() {
    let curve = "10 10 moveto 10 40 40 40 40 10 curveto stroke";
    for (body, want) in [("30 rotate 2 -2 scale 2 setlinewidth", 4.0), ("2 2.004 scale 2 setlinewidth", 4.004)] {
        let r = read(&format!("{body} {curve}"));
        let width = stroke(&objects(&r.document)[0]).map(|st| st.width);
        assert!(width.is_some_and(|w| (w - want).abs() < 1e-3), "{body}: {width:?}");
    }
    let r = read(&format!("4 1 scale 0 setlinewidth {curve}"));
    assert_eq!(stroke(&objects(&r.document)[0]).map(|st| st.width), Some(crate::import::graphics::HAIRLINE));
    // So does one thinner than a hairline where it is widest.
    let r = read(&format!("4 1 scale 0.05 setlinewidth {curve}"));
    let width = stroke(&objects(&r.document)[0]).map(|st| st.width);
    assert!(width.is_some_and(|w| (w - 0.1).abs() < 1e-9), "{width:?}");
    // And one thinner than a hairline in one direction, wider as it is in another.
    let r = read("10 0.01 scale 1 setlinewidth 1 1000 moveto 1 9000 lineto 9 9000 lineto stroke");
    let width = stroke(&objects(&r.document)[0]).map(|st| st.width);
    assert!(width.is_some_and(|w| (w - 0.1f64.sqrt()).abs() < 1e-9), "{width:?}");
    // A straight one along an axis has the weight and the dashes the transform gives it there.
    for (width, want) in [(0.05, 0.05), (0.0, crate::import::graphics::HAIRLINE)] {
        let r = read(&format!("4 1 scale {width} setlinewidth [5 5] 0 setdash 5 50 moveto 20 50 lineto stroke"));
        let o = objects(&r.document);
        let st = stroke(&o[0]).unwrap();
        let dash = st.dash.as_ref().unwrap();
        assert!((st.width - want).abs() < 1e-9 && dash.pattern.iter().all(|d| (d - 20.0).abs() < 1e-9), "{st:?}");
    }
}

/// `strokepath` outlines the line as the transform stretches it, and the outline `stroke` draws
/// under a stretch counts against the operation budget as `strokepath`'s does.
#[test]
fn strokepath_and_the_budget_follow_a_stretch() {
    let r = read("2 setlinewidth 4 1 scale 10 10 moveto 10 90 lineto strokepath fill");
    let line = &objects(&r.document)[0];
    assert!(near(bounds(line), Rect::new(36.0, 10.0, 44.0, 90.0)), "{:?}", bounds(line));
    // One line of 4,950 dashes, far outside the page: a few operations and an outline of more
    // than 40,000 elements.
    with_ops_limit(30_000, || runs_out_of_budget("4 1 scale 1 setlinecap [1] 0 setdash 1e7 0 moveto 9900 0 rlineto stroke"));
    // A path of 1,000 curves too far away to outline, stroked 100 times: about 9,000 operations
    // besides the path elements read each time.
    with_ops_limit(30_000, || {
        runs_out_of_budget("4 1 scale 2 setlinewidth 1e7 0 moveto 1000 { 0 10 10 10 10 0 rcurveto } repeat 100 { gsave stroke grestore } repeat");
    });
}

/// A line all of which falls in a gap of its dashes paints nothing, and a line that goes on after
/// `closepath` without a moveto starts where the closed subpath did (PLRM 3rd ed., `closepath` in
/// chapter 8).
#[test]
fn stretched_dashes_fall_where_the_line_has_them() {
    let r = read("0 0 10 10 rectfill 4 1 scale 2 setlinewidth 1 setlinecap [5 100] 10 setdash 0 50 moveto 90 50 lineto stroke");
    assert_eq!(objects(&r.document).len(), 1, "{:?}", objects(&r.document));
    let r = read("4 1 scale 2 setlinewidth [3 1] 0 setdash 5 20 moveto 10 20 lineto 10 60 lineto closepath 10 0 rlineto stroke");
    let line = &objects(&r.document)[0];
    assert!(stroke(line).is_none() && filled_at(line, 45.0, 80.0) && !filled_at(line, 50.0, 80.0) && filled_at(line, 56.0, 80.0), "{line:?}");
}

/// A line in the cell of a pattern that its matrix enlarges is judged by the size it is shown at:
/// one that is thin in the cell and wide on the page comes in as its outline.
#[test]
fn a_stretched_line_in_an_enlarged_pattern_is_its_outline() {
    let cell = |matrix: &str| {
        let r = read(&format!(
            "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop 2 1 scale 0.1 setlinewidth 0.1 0.1 moveto 0.4 0.9 lineto stroke }} >> {matrix} makepattern setpattern \
             0 0 100 100 rectfill"
        ));
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        stroke(&r.document.patterns[0].art[0]).is_none()
    };
    assert!(cell("[100 0 0 100 0 0]"));
    assert!(!cell("matrix"), "0.2 pt at its widest");
    // Made at both sizes, the pattern is two swatches; one whose art does not depend on its size
    // is one.
    for (body, want) in [("0.1 0.1 moveto 0.4 0.9 lineto stroke", 2), ("0 0 0.2 0.2 rectfill", 1)] {
        let r = read(&format!(
            "/p << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop 2 1 scale 0.1 setlinewidth {body} }} >> def \
             p matrix makepattern setpattern 0 0 50 50 rectfill p [100 0 0 100 0 0] makepattern setpattern 50 50 50 50 rectfill"
        ));
        assert_eq!(r.document.patterns.len(), want, "{body}: {:?}", r.warnings);
    }
}

/// Once the outlines of lines hold as many points as the import makes of them, the lines after
/// them stay strokes of the mean weight, with a note, and the rest of the file is still read.
#[test]
fn lines_past_the_limit_on_outlines_keep_a_mean_weight() {
    // Lines far outside the page, which are left out, then one on it.
    let r = read(
        "gsave 4 1 scale 1 setlinecap [1] 0 setdash 150 { newpath 1e7 0 moveto 9900 0 rlineto stroke } repeat grestore \
         newpath 4 1 scale 2 setlinewidth 5 20 moveto 20 80 lineto stroke 0 0 1 1 rectfill",
    );
    let o = objects(&r.document);
    let [line, _] = &o[..] else { panic!("a line and a square: {o:?}") };
    assert!(stroke(line).is_some_and(|st| (st.width - 4.0).abs() < 1e-9), "{line:?}");
    assert!(r.warnings.iter().any(|w| w.contains("have one weight")), "{:?}", r.warnings);
    // So does a line with more dashes than are cut, which keeps its dashes.
    let r = read("4 1 scale 1 setlinewidth 1 setlinecap [0.0001 0.0001] 0 setdash 1 50 moveto 24 50 lineto stroke");
    let o = objects(&r.document);
    assert!(stroke(&o[0]).is_some_and(|st| st.dash.is_some()), "{:?}", o[0]);
    assert!(r.warnings.iter().any(|w| w.contains("have one weight")), "{:?}", r.warnings);
    // And one with more curves than are outlined, or with curves far off the page.
    let r = read("4 1 scale 2 setlinewidth 5 50 moveto 20000 { 5 80 20 80 20 50 curveto 20 20 5 20 5 50 curveto } repeat stroke");
    assert!(stroke(&objects(&r.document)[0]).is_some(), "{:?}", r.warnings);
    let r = read("0 0 10 10 rectfill 4 1 scale 2 setlinewidth 0 0 moveto 1e15 0 1e15 3e15 0 2e15 curveto stroke");
    assert_eq!(objects(&r.document).len(), 1, "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("have one weight")), "{:?}", r.warnings);
}

/// A dashed line is outlined by `stroke` only when its curves are on the page and few enough, and by
/// `strokepath` wherever they are.
#[test]
fn dashed_curves_out_of_the_limits_keep_a_mean_weight() {
    let mean_weight = |body: &str| {
        let r = read(&format!("4 1 scale 2 setlinewidth [5 5] 0 setdash {body} 0 0 1 1 rectfill"));
        r.warnings.iter().any(|w| w.contains("have one weight"))
    };
    assert!(!mean_weight("5 50 moveto 5 80 20 80 20 50 curveto stroke"));
    assert!(mean_weight("0 0 moveto 1e6 0 1e6 3e6 0 2e6 curveto stroke"));
    assert!(mean_weight("5 50 moveto 10000 { 5 80 20 80 20 50 curveto 20 20 5 20 5 50 curveto } repeat stroke"));
    assert!(!mean_weight("5 50 moveto 5 80 20 80 20 50 curveto strokepath fill"));
    assert!(!mean_weight("0 0 moveto 1e6 0 1e6 3e6 0 2e6 curveto strokepath fill"));
    assert!(!mean_weight("0 0 moveto 1e15 0 1e15 3e15 0 2e15 curveto strokepath fill"));
    assert!(!mean_weight("5 50 moveto 5 80 20 80 20 50 curveto 2e6 50 lineto strokepath fill"));
}

/// The outline of a stretched line comes with the line as a stroke of its mean weight, along the
/// whole path whatever its dashes show, for the text object it may be a part of.
#[test]
fn the_outline_of_a_line_comes_with_its_stroke() {
    let r = read("4 1 scale 2 setlinewidth [2 100] 0 setdash 1 setlinejoin 5 20 moveto 5 80 lineto 20 80 lineto gsave fill grestore stroke");
    let o = objects(&r.document);
    let [_, line] = &o[..] else { panic!("a fill and an outline: {o:?}") };
    assert!(bounds(line).height() < 10.0, "one dash: {:?}", bounds(line));
    // 4 pt wide on the mean.
    let b = r.line_strokes[&line.id].visual_bounds().unwrap();
    assert!(near(b, Rect::new(18.0, 18.0, 80.0, 80.0)), "{b:?}");
    // The spike of a sharp corner is no part of it: how long it is depends on the stretch.
    let r = read("1 3 scale 1 setlinewidth 10 5 moveto 15 25 lineto 20 5 lineto stroke");
    let line = &objects(&r.document)[0];
    let b = r.line_strokes[&line.id].visual_bounds().unwrap();
    assert!(b.y0 > 24.0 && b.y0 < 24.2, "a round join of 1.73 pt at y = 25: {b:?}");
}

/// The matrix `rectstroke` takes applies to the line, not to the rectangle, and what follows is
/// drawn without it (PLRM 3rd ed., `rectstroke` in chapter 8).
#[test]
fn the_matrix_of_rectstroke_applies_to_the_line() {
    let r = read("2 setlinewidth 20 20 60 60 [3 0 0 3 5 5] rectstroke 20 20 60 60 [4 0 0 1 0 0] rectstroke 0 0 10 10 rectfill");
    let o = objects(&r.document);
    let [even, stretched, after] = &o[..] else { panic!("three objects: {o:?}") };
    assert!(stroke(even).is_some_and(|st| (st.width - 6.0).abs() < 1e-9), "{even:?}");
    assert!(near(bounds(even), Rect::new(20.0, 20.0, 80.0, 80.0)), "{:?}", bounds(even));
    assert!(stroke(stretched).is_none() && near(bounds(stretched), Rect::new(16.0, 19.0, 84.0, 81.0)), "{:?}", bounds(stretched));
    assert!(near(bounds(after), Rect::new(0.0, 90.0, 10.0, 100.0)), "{:?}", bounds(after));
}

/// The miter limit and dashes of a stroke are kept within the ranges a document takes.
#[test]
fn stroke_numbers_are_kept_in_range() {
    let max = vectorcraft_doc::MAX_COORD;
    let r = read("2 setlinewidth 900 setmiterlimit [90000000 2] 0 setdash 0 0 moveto 10 0 lineto stroke");
    let objects = objects(&r.document);
    let st = stroke(&objects[0]).unwrap();
    assert_eq!((st.width, st.miter_limit), (2.0, 500.0));
    assert_eq!(st.dash.as_ref().map(|d| (d.pattern.clone(), d.offset)), Some((vec![max, 2.0], 0.0)));
}

/// `strokepath` outlines the line at the width the program sets, also past the widest stroke a
/// document takes: the outline of a line 6,000,000 points wide is that high.
#[test]
fn strokepath_outlines_the_whole_width_of_a_line() {
    check("6000000 setlinewidth 0 0 moveto 10 0 lineto strokepath pathbbox exch pop exch sub exch pop 6000000 sub abs 1 lt");
}

/// `setdash` takes a dash pattern of up to 65,535 entries, the most elements an array has in a
/// typical implementation (PLRM 3rd ed., Table B.1), and raises `limitcheck` for a longer one.
#[test]
fn dash_patterns_hold_at_most_65535_entries() {
    let dash = |n: usize| format!("/a {n} array def 0 1 {} {{ a exch 1 put }} for a 0 setdash", n - 1);
    check(&format!("{} currentdash pop length 65535 eq", dash(65535)));
    let r = read(&format!("0 0 10 10 rectfill {}", dash(65536)));
    assert_eq!(objects(&r.document).len(), 1, "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("limitcheck in `setdash`")), "{:?}", r.warnings);
}

/// Saved and copied graphics states share the dash pattern, and `setdash`, `currentdash` and
/// each stroke count the entries they read or copy against the budgets. Under a pattern of
/// 65,535 entries, the states that `gsave`, `grestore`, `gstate`, `currentgstate` and `setgstate`
/// save, make or set hold that one pattern, 4,000,000 passes of `gsave grestore` and 2,000,000
/// passes of `gstate currentgstate setgstate` finish, and loops of `setdash`, `currentdash` and
/// `strokepath` run out of a budget.
#[test]
fn work_on_the_longest_dash_pattern_ends_soon() {
    let dash = "0 0 10 10 rectfill /a 65535 array def 0 1 65534 { a exch 1 put } for a 0 setdash";
    let shared = run_looking(&format!("{dash} gsave gsave grestore gstate gstate currentgstate dup setgstate"), |it| {
        let Some(saved) = it.saved.last().map(|g| g.dash.clone()) else { return false };
        let made: Vec<_> = it.stack.iter().filter_map(|o| if let Obj::GState(g) = o { Some(g.dash.clone()) } else { None }).collect();
        saved.len() == 65_535 && made.len() == 2 && made.iter().chain([&it.g.dash]).all(|m| std::rc::Rc::ptr_eq(m, &saved))
    });
    assert!(shared);
    for body in ["4000000 { gsave grestore } repeat", "2000000 { gstate currentgstate setgstate } repeat"] {
        let r = read_soon(&format!("{dash} {body} 20 20 10 10 rectfill"));
        assert_eq!(objects(&r.document).len(), 2, "{body}: {:?}", r.warnings);
        assert!(r.warnings.is_empty(), "{body}: {:?}", r.warnings);
    }
    for (body, why) in [
        ("{ a 0 setdash } loop", "runs too long"),
        ("{ currentdash pop pop } loop", "uses too much memory"),
        ("{ newpath 0 0 moveto 100 0 lineto strokepath } loop", "runs too long"),
    ] {
        let r = read_soon(&format!("{dash} {body}"));
        assert_eq!(objects(&r.document).len(), 1, "{body}: {:?}", r.warnings);
        assert!(r.warnings.iter().any(|w| w.contains(why)), "{body}: {:?}", r.warnings);
    }
}

#[test]
fn a_chain_of_filters_over_the_program_is_bounded() {
    let r = read_soon("0 0 10 10 rectfill currentfile 100 { 0 (x) /SubFileDecode filter } repeat pop 20 20 10 10 rectfill");
    assert!(r.warnings.iter().any(|w| w.contains("too many filters")), "{:?}", r.warnings);
    let r = read_soon("0 0 10 10 rectfill currentfile 3 { 0 (x) /SubFileDecode filter } repeat pop 20 20 10 10 rectfill");
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

#[test]
fn procedures_bind_def_loops_and_dictionaries() {
    let r = read(
        "/bd {bind def} bind def /sq {newpath moveto 10 0 rlineto 0 10 rlineto -10 0 rlineto closepath fill} bd \
         0 20 60 {0 sq} for 3 {} repeat /n 0 def {n 1 add /n exch def n 2 ge {exit} if} loop \
         5 dict begin /x 70 def x 70 sq end \
         << /a 1 /b 2 >> /b get 2 eq {0 0 sq} if \
         [1 2 3] {pop} forall (abc) length 3 eq {80 80 sq} if \
         /nothing where {pop} {80 0 sq} ifelse {nonsense} stopped {90 90 moveto 95 95 lineto stroke} if",
    );
    let o = objects(&r.document);
    // Four squares from the loop, one in the dictionary, one from get, one from length, one from
    // where, the stroke after stopped.
    assert_eq!(o.len(), 9, "{:?}", r.warnings);
    assert!(near(bounds(&o[3]), Rect::new(60.0, 90.0, 70.0, 100.0)));
    assert!(near(bounds(&o[4]), Rect::new(70.0, 20.0, 80.0, 30.0)));
}

#[test]
fn a_fill_then_a_stroke_of_the_same_path_is_one_object() {
    let r = read("10 10 moveto 50 50 lineto 90 10 lineto closepath gsave 1 0 0 setrgbcolor fill grestore 0 0 1 setrgbcolor stroke");
    let o = objects(&r.document);
    assert_eq!(o.len(), 1);
    assert_eq!(fill(&o[0]), Some(&Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    assert_eq!(stroke(&o[0]).unwrap().paint, Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
}

#[test]
fn clips_become_clipping_groups() {
    let r = read("gsave 0 0 50 50 rectclip 0 0 100 100 rectfill 10 10 5 5 rectfill grestore 60 60 5 5 rectfill");
    let o = objects(&r.document);
    assert_eq!(o.len(), 2);
    let NodeKind::Group { children, clip: true } = &o[0].kind else { panic!("{:?}", o[0].kind) };
    assert_eq!(children.len(), 3);
    assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }));
    assert!(near(bounds(&children[0]), Rect::new(0.0, 50.0, 50.0, 100.0)));
    // A clip around the whole page clips nothing.
    let o = objects(&read("0 0 100 100 rectclip 1 1 5 5 rectfill").document);
    assert!(matches!(o[0].kind, NodeKind::Path { .. }));
    // eoclip of a path.
    let o = objects(&read("10 10 moveto 30 10 lineto 30 30 lineto closepath eoclip newpath 0 0 50 50 rectfill").document);
    assert!(matches!(o[0].kind, NodeKind::Group { clip: true, .. }));
    // #1542: a diamond touching the page edges has the page as its bounding box but still clips.
    let o = objects(&read("50 0 moveto 100 50 lineto 50 100 lineto 0 50 lineto closepath clip newpath 0 0 100 100 rectfill").document);
    assert!(matches!(o[0].kind, NodeKind::Group { clip: true, .. }), "{:?}", o[0].kind);
    // A turned square around the whole page clips nothing.
    let o = objects(&read("50 -60 moveto 160 50 lineto 50 160 lineto -60 50 lineto closepath clip newpath 0 0 100 100 rectfill").document);
    assert!(matches!(o[0].kind, NodeKind::Path { .. }), "{:?}", o[0].kind);
}

#[test]
fn clips_nest_only_so_deep() {
    // Each clip inside the last one used to nest a clipping group one level deeper, past the stack.
    let r = read("1 1 200000 { pop 0 0 50 50 rectclip } for 1 1 5 5 rectfill");
    let mut depth = 0;
    let mut n = objects(&r.document)[0].clone();
    while let NodeKind::Group { children, clip: true } = &n.kind {
        depth += 1;
        n = children.last().unwrap().clone();
    }
    assert_eq!(depth, vectorcraft_doc::clipnest::MAX_NEST);
    assert!(r.warnings.iter().any(|w| w.contains("clips nested more than")), "{:?}", r.warnings);
}

#[test]
fn shadings_become_gradients() {
    let axial =
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>";
    let r = read(&format!("gsave 10 10 moveto 90 10 lineto 50 90 lineto closepath clip newpath {axial} shfill grestore"));
    let o = objects(&r.document);
    // The clip path filled with the gradient.
    assert_eq!(o.len(), 1, "{o:?}");
    let Some(Paint::Gradient(g)) = fill(&o[0]) else { panic!("{:?}", o[0]) };
    assert_eq!(g.gradient.kind, GradientKind::Linear);
    assert_eq!(g.gradient.stops.len(), 2);
    assert_eq!(g.gradient.stops[1].color, Color::rgb(0.0, 0.0, 1.0));
    let geom = g.geom.unwrap();
    assert_eq!((geom.start, geom.end), (Point::new(0.0, 100.0), Point::new(100.0, 100.0)));
    // Stitched functions keep their bounds as stops; radial shadings, and shading patterns.
    let radial = "<< /ShadingType 3 /ColorSpace /DeviceGray /Coords [50 50 0 50 50 40] /Function << /FunctionType 3 /Domain [0 1] /Bounds [0.25] /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>] >> >>";
    let r = read(&format!("<< /PatternType 2 /Shading {radial} >> matrix makepattern setpattern 0 0 100 100 rectfill"));
    let o = objects(&r.document);
    let Some(Paint::Gradient(g)) = fill(&o[0]) else { panic!() };
    assert_eq!(g.gradient.kind, GradientKind::Radial);
    let offsets: Vec<f32> = g.gradient.stops.iter().map(|s| s.offset).collect();
    assert_eq!(offsets, vec![0.0, 0.25, 1.0]);
    // Pieces that don't meet at a bound make a hard stop: the colour before the bound and the
    // one after it, at the same offset (the PDF reader does the same).
    let hard = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 200 0] /Function << /FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>] >> >>";
    let r = read(&format!("0 0 200 50 rectclip {hard} shfill"));
    let o = objects(&r.document);
    let Some(Paint::Gradient(g)) = fill(&o[0]) else { panic!("{:?}", o[0]) };
    let stops: Vec<(f32, Color)> = g.gradient.stops.iter().map(|s| (s.offset, s.color)).collect();
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    assert_eq!(stops.len(), 4, "{stops:?}");
    assert_eq!((stops[0], stops[3]), ((0.0, red), (1.0, blue)), "{stops:?}");
    assert_eq!((stops[1].0, stops[2]), (0.5, (0.5, red)), "{stops:?}");
    let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6);
    assert!(near(stops[1].1.to_rgb(), blue.to_rgb()), "{stops:?}");
}

/// #3585: arithmetic that overflows to infinity or NaN is an `undefinedresult` error, so a
/// non-finite number never reaches a shading function's `Domain` (where it used to panic).
#[test]
fn non_finite_arithmetic_is_undefinedresult() {
    let errs = |body: &str| {
        let r = read(&format!("0 0 10 10 rectfill {body}"));
        assert_eq!(objects(&r.document).len(), 1, "{body}: {:?}", r.warnings);
        r.warnings.iter().any(|w| w.contains("undefinedresult"))
    };
    for body in [
        "1.7e308 1.7e308 add pop",
        "-1.7e308 1.7e308 sub pop",
        "1e300 1e300 mul pop",
        "-1 ln pop",
        "0 ln pop",
        "-1 log pop",
        "-1 sqrt pop",
        "10 400 exp pop",
    ] {
        assert!(errs(body), "{body}");
    }
    let axial =
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [n n] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>";
    assert!(errs(&format!("/n 1e300 1e300 mul dup sub def 0 0 100 100 rectclip {axial} shfill")));
    // A sampled function with a Size below 1 is a rangecheck, not a panic.
    let sampled = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function << /FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1] /Size [0.5] /BitsPerSample 8 /DataSource (abc) >> >>";
    let r = read(&format!("0 0 10 10 rectfill gsave 0 0 100 100 rectclip {sampled} shfill grestore"));
    assert!(!objects(&r.document).is_empty(), "{:?}", r.warnings);
}

/// Tiling patterns are found again through a hash of what tells them apart. A program that sets
/// 200,000 different patterns and also sets 200,001 spot inks reads them all, and its 200,000
/// pattern lookups compare at most 200,000 earlier patterns in all; going through every pattern
/// made so far would compare about 2 × 10^10. The test does not count or time the spot ink
/// lookups. Patterns are named Pattern 1, Pattern 2 and so on in the order they are made. A
/// pattern made again from its prototype is the same pattern, and so is an uncolored pattern set
/// again in a color it was set in before.
#[test]
fn many_tiling_patterns_are_found_again_through_a_hash() {
    let r = read(
        "/pp { pop 0 0 1 1 rectfill } def \
         /a << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 2 /YStep 2 /PaintProc /pp load >> def \
         /b << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 3 /YStep 2 /PaintProc /pp load >> def \
         /u << /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 1 1] /XStep 2 /YStep 2 /PaintProc /pp load >> matrix makepattern def \
         a matrix makepattern setpattern 0 0 10 10 rectfill b matrix makepattern setpattern 10 0 10 10 rectfill \
         a [2 0 0 2 0 0] makepattern setpattern 20 0 10 10 rectfill /DeviceRGB setcolorspace \
         1 0 0 u setpattern 30 0 10 10 rectfill 0 0 1 u setpattern 40 0 10 10 rectfill 1 0 0 u setpattern 50 0 10 10 rectfill",
    );
    let d = &r.document;
    let names: Vec<&str> = d.patterns.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Pattern 1", "Pattern 2", "Pattern 3", "Pattern 4"]);
    let fills: Vec<String> = objects(d)
        .iter()
        .map(|o| match fill(o) {
            Some(Paint::Pattern { pattern, .. }) => pattern.clone(),
            p => panic!("{p:?}"),
        })
        .collect();
    assert_eq!(fills, ["Pattern 1", "Pattern 2", "Pattern 1", "Pattern 3", "Pattern 4", "Pattern 3"]);
    assert!(names.iter().all(|n| d.swatch(n).is_some_and(|s| matches!(s.paint, Paint::Pattern { .. }))));
    // 100,000 patterns whose cells differ, an uncolored pattern in 100,000 tints of an ink that is
    // white at every tint (only the tint tells those patterns apart), and 200,000 more inks.
    let (r, compared) = read_counting_tilings(
        "0 1 99999 { /i exch def << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep i 2 add /YStep 1 \
         /PaintProc { pop 0 0 1 1 rectfill } >> matrix makepattern setpattern } for \
         [/Separation (Spot) /DeviceGray { pop 1 }] setcolorspace \
         /p << /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 1 1] /XStep 2 /YStep 2 /PaintProc { pop 0 0 1 1 rectfill } >> \
         matrix makepattern def 0 1 99999 { 100000 div p setpattern } for \
         0 1 199999 { /i exch def [/Separation i 8 string cvs /DeviceGray {}] setcolorspace } for 0 0 1 1 rectfill",
    );
    assert!(compared <= 200_000, "{compared} patterns compared");
    let d = &r.document;
    assert_eq!(d.patterns.len(), 200_000);
    assert!(d.patterns.iter().enumerate().all(|(i, p)| p.name == format!("Pattern {}", i + 1)));
    assert_eq!(d.swatches.iter().filter(|s| matches!(s.paint, Paint::Pattern { .. })).count(), 200_000);
    assert_eq!(d.swatches.iter().filter(|s| s.spot).count(), 200_001);
}

#[test]
fn images_and_image_masks() {
    // 2 × 2 RGB from hex data in the file, through a procedure.
    let r = read(
        "10 10 translate 20 20 scale 2 2 8 [2 0 0 -2 0 2] {currentfile 6 string readhexstring pop} false 3 colorimage\nff000000ff000000ffffffff\n",
    );
    let o = objects(&r.document);
    let NodeKind::Image(im) = &o[0].kind else { panic!("{:?} {:?}", o, r.warnings) };
    assert_eq!((im.width, im.height), (2, 2));
    assert!(near(bounds(&o[0]), Rect::new(10.0, 70.0, 30.0, 90.0)), "{:?}", bounds(&o[0]));
    let png = craft_image_codecs::decode(&r.document.images[&im.key].bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    assert_eq!(png.get_pixel(0, 0).0, [255, 0, 0, 255]);
    assert_eq!(png.get_pixel(1, 1).0, [255, 255, 255, 255]);
    // The dictionary form through ASCII85 and run-length filters, grey with a decode array.
    let rl = crate::ps::ascii85(&[1, 0, 255, 128]);
    let r = read(&format!(
        "/src currentfile /ASCII85Decode filter /RunLengthDecode filter def /DeviceGray setcolorspace \
         << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent 8 /Decode [1 0] /ImageMatrix [2 0 0 1 0 0] /DataSource src >> image\n{rl}"
    ));
    let NodeKind::Image(im) = &objects(&r.document)[0].kind else { panic!("{:?}", r.warnings) };
    let png = craft_image_codecs::decode(&r.document.images[&im.key].bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    assert_eq!((png.get_pixel(0, 0).0, png.get_pixel(1, 0).0), ([255, 255, 255, 255], [0, 0, 0, 255]));
    // An image mask paints the current colour where its bits say: black there and white elsewhere
    // in a grayscale image that the colour colorizes.
    let r = read("1 0 0 setrgbcolor 8 1 true [8 0 0 1 0 0] <f0> imagemask");
    let NodeKind::Image(im) = &objects(&r.document)[0].kind else { panic!() };
    assert_eq!(objects(&r.document)[0].extras().colorize.as_deref(), Some(&Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    let png = craft_image_codecs::decode(&r.document.images[&im.key].bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    assert_eq!((png.get_pixel(0, 0).0, png.get_pixel(7, 0).0), ([0, 0, 0, 255], [255, 255, 255, 255]));
}

#[test]
fn type_becomes_point_type_in_the_font_named() {
    let r = read("/Helvetica-Bold findfont 12 scalefont setfont 10 20 moveto (Hi) show (!) show");
    let o = objects(&r.document);
    assert_eq!(o.len(), 2);
    let NodeKind::Text(t) = &o[0].kind else { panic!() };
    assert_eq!(t.plain_text(), "Hi");
    let style = &t.runs[0].style;
    assert_eq!((style.font_family.as_str(), style.font_style.as_str()), ("Helvetica", "Bold"));
    assert!((style.size - 12.0).abs() < 1e-6);
    // On the baseline at (10, 80) in the document, upright.
    assert!((t.xf.translation().x - 10.0).abs() < 1e-6 && (t.xf.translation().y - 80.0).abs() < 1e-6, "{:?}", t.xf);
    assert!((t.xf.as_coeffs()[0] - 1.0).abs() < 1e-6 && (t.xf.as_coeffs()[3] - 1.0).abs() < 1e-6, "{:?}", t.xf);
    // The second show starts where the first ended.
    let NodeKind::Text(t2) = &o[1].kind else { panic!() };
    assert!(t2.xf.translation().x > 15.0);
    assert_eq!(crate::family_style("ABCDEF+TimesNewRomanPS-BoldItalicMT"), ("Times New Roman".into(), "Bold Italic".into()));
    assert_eq!(crate::family_style("Times-Roman"), ("Times".into(), "Regular".into()));
}

/// Type painted with a gradient or a pattern shows it where a rectangle painted with the same one
/// does: shown whole, tracked, moved ahead by its first code, and character by character.
#[test]
fn gradients_and_patterns_on_type_stay_where_the_file_puts_them() {
    use craft_geom::Affine;
    let shading = |kind: u8, coords: &str| {
        format!(
            "<< /PatternType 2 /Shading << /ShadingType {kind} /ColorSpace /DeviceRGB /Coords [{coords}] /Extend [true true] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> matrix makepattern"
        )
    };
    let tiles = "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 \
                 /PaintProc { pop 1 0 0 setrgbcolor 0 0 5 5 rectfill } >> [1 0 0 1 3 4] makepattern";
    for paint in [&shading(2, "0 20 30 90"), &shading(3, "40 50 5 50 60 45"), tiles] {
        for show in [
            "5 60 moveto (Hi) show",
            "5 60 moveto 2 0 (Hi) ashow",
            "5 60 moveto (\\001Hi) [9 12 9] xshow",
            "5 60 moveto (Hi) [12 3 9 3] xyshow",
            "30 20 translate 30 rotate 1.5 0.5 scale 0 0 moveto (Hi) show",
        ] {
            let r = read(&format!("{paint} setpattern 0 0 100 100 rectfill /Helvetica findfont 18 scalefont setfont {show}"));
            let o = objects(&r.document);
            let page = fill(&o[0]).expect("the rectangle");
            let texts: Vec<_> = o.iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t) } else { None }).collect();
            assert!(!texts.is_empty(), "{show}: {o:?}");
            for t in texts {
                for run in &t.runs {
                    match (page, &run.style.fill) {
                        (Paint::Gradient(a), Paint::Gradient(b)) => {
                            for p in [Point::new(0.0, 0.0), Point::new(90.0, 10.0), Point::new(30.0, 80.0)] {
                                let level = |g: &vectorcraft_color::GradientPaint, p| g.geom.unwrap().param_at(a.gradient.kind, p);
                                let (want, got) = (level(a, p), level(b, t.xf.inverse() * p));
                                assert!((want - got).abs() < 1e-6, "{show}: {got} for {want} at {p:?}");
                            }
                        }
                        (Paint::Pattern { pattern: a, xf: page }, Paint::Pattern { pattern: b, xf: own }) => {
                            let own: Affine = t.xf * *own;
                            assert_eq!(a, b);
                            for (a, b) in page.as_coeffs().into_iter().zip(own.as_coeffs()) {
                                assert!((a - b).abs() < 1e-6, "{show}: {own:?} for {page:?}");
                            }
                        }
                        (page, own) => panic!("{show}: {page:?} and {own:?}"),
                    }
                }
            }
        }
    }
}

#[test]
fn the_writers_own_output_reads_back() {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Dash};
    let mut d = Document::new(200.0, 100.0);
    let layer = d.layers[0].id;
    let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0);
    let mut red = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 60.0)), look);
    if let Some(AppearanceItem::Stroke(s)) = red.appearance.items.iter_mut().find(|i| matches!(i, AppearanceItem::Stroke(_))) {
        s.dash = Some(Dash { pattern: vec![6.0, 3.0], offset: 0.0, align_corners: false });
        s.cap = LineCap::Round;
    }
    d.insert(Some(layer), 0, red).unwrap();
    let mut g = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
    g.geom = Some(vectorcraft_color::GradientGeom { start: Point::new(110.0, 50.0), end: Point::new(190.0, 50.0), aspect: 1.0, focal: None });
    let grad = Node::path(
        d.alloc_id(),
        shapes::ellipse(Rect::new(110.0, 10.0, 190.0, 90.0)),
        Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0),
    );
    d.insert(Some(layer), 1, grad).unwrap();
    for level in [Level::Three, Level::Two] {
        let r = d.artboards[0].rect;
        let o = EpsOptions { region: r, origin: Point::new(r.x0, r.y1), preview: Preview::None, level, ..EpsOptions::default() };
        let bytes = crate::export(&d, &o, None, None).unwrap().bytes;
        let back = import(&bytes).unwrap();
        assert!(back.warnings.is_empty(), "{level:?}: {:?}", back.warnings);
        assert_eq!(back.document.artboards[0].rect, Rect::new(0.0, 0.0, 200.0, 100.0));
        let objs = all(&back.document);
        let rect = objs.iter().find(|n| fill(n).is_some_and(|p| p.color() == Some(Color::rgb(1.0, 0.0, 0.0)))).unwrap();
        assert!(near(bounds(rect), Rect::new(10.0, 10.0, 90.0, 60.0)), "{:?}", bounds(rect));
        let st = objs.iter().find_map(|n| stroke(n)).unwrap();
        assert_eq!((st.width, st.cap, st.dash.as_ref().unwrap().pattern.clone()), (4.0, LineCap::Round, vec![6.0, 3.0]));
        // Level 3 writes the gradient as a shading (a gradient again); level 2 as bands.
        let gradients = objs.iter().filter(|n| matches!(fill(n), Some(Paint::Gradient(_)))).count();
        assert_eq!(gradients, usize::from(level == Level::Three), "{level:?}");
    }
}

#[test]
fn an_unreadable_program_falls_back_to_the_preview() {
    let ps = eps("0 0 10 10 rectfill frobnicate");
    let tiff = crate::tiff::encode(&Raster { width: 4, height: 4, rgba: [0, 128, 0, 255].repeat(16) }, false, false).unwrap();
    let bytes = crate::dos_eps(&ps, &tiff).unwrap();
    let r = import(&bytes).unwrap();
    assert!(r.preview);
    assert!(r.warnings[0].contains("frobnicate") && r.warnings[0].contains("preview"), "{:?}", r.warnings);
    let o = objects(&r.document);
    let NodeKind::Image(im) = &o[0].kind else { panic!() };
    assert_eq!((im.width, im.height), (4, 4));
    assert!(near(bounds(&o[0]), Rect::new(0.0, 0.0, 100.0, 100.0)));
    // Without a preview, what was drawn before the error stays, with a warning.
    let r = import(&ps).unwrap();
    assert!(!r.preview && objects(&r.document).len() == 1);
    assert!(r.warnings[0].contains("frobnicate"), "{:?}", r.warnings);
}

/// What a program drew before an error is made into a document only when the import gives that
/// document: not for a file that comes in as its preview, or through its layers instead.
#[test]
fn art_drawn_before_an_error_is_made_into_a_document_only_when_the_import_gives_it() {
    let finished = |bytes: &[u8]| {
        FINISHED.set(0);
        let read = import(bytes).unwrap();
        (read, FINISHED.get())
    };
    let ps = eps("0 0 10 10 rectfill frobnicate");
    let tiff = crate::tiff::encode(&Raster { width: 4, height: 4, rgba: [0, 128, 0, 255].repeat(16) }, false, false).unwrap();
    let (read, count) = finished(&crate::dos_eps(&ps, &tiff).unwrap());
    assert!(read.preview);
    assert_eq!(count, 0, "the preview is shown");
    // Its prolog draws, then uses a name it doesn't define; the reader of the layers skips it.
    let layered = NAMED_PROLOG.replace("%%BeginProlog\n", "%%BeginProlog\n0 0 10 10 rectfill\n");
    let (read, count) = finished(layered.as_bytes());
    assert_eq!(read.document.layers.len(), 2);
    assert_eq!(count, 0, "the layers are read");
    let (read, count) = finished(&ps);
    assert_eq!(objects(&read.document).len(), 1);
    assert_eq!(count, 1, "the art up to the error is kept");
}

#[test]
fn garbage_and_runaway_programs_are_refused() {
    assert!(import(b"").is_err());
    assert!(import(b"hello world").is_err());
    assert!(import(&[0xC5, 0xD0, 0xD3, 0xC6, 0xff, 0xff]).is_err());
    let e = import(b"%!PS\nfoo bar").unwrap_err();
    assert!(e.contains("foo"), "{e}");
    for body in ["{} loop", "/f {f} def f", "0 1 1e300 {pop} for", "[ 0 1 200000 {} for ]", "1000000000 array", "(abc", "{ 1 2"] {
        assert!(import(&eps(body)).is_err(), "{body}");
    }
    // Damaged numbers draw nothing far away.
    let r = read("1e300 1e300 moveto 1e301 0 lineto stroke 0 0 1 1 rectfill");
    assert_eq!(objects(&r.document).len(), 1);
}

#[test]
fn the_bounding_box_comes_from_the_header_or_the_trailer() {
    let d = Dsc::read(b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 1 2 30 40\n%%HiResBoundingBox: 1.5 2.5 29.5 39.5\n%%EndComments\n");
    assert_eq!(d.bbox, Some([1.5, 2.5, 29.5, 39.5]));
    let d = Dsc::read(b"%!PS-Adobe-3.0\n%%BoundingBox: (atend)\n%%Pages: 3\n%%EndComments\nshowpage\n%%Trailer\n%%BoundingBox: 0 0 10 20\n");
    assert_eq!((d.bbox, d.pages), (Some([0.0, 0.0, 10.0, 20.0]), Some(3)));
    let d = Dsc::read(b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 200000 200000\n%%BoundingBox: 0 0 40 50\n%%EndComments\n");
    assert_eq!(d.bbox, Some([0.0, 0.0, 40.0, 50.0]));
    let r = import(b"%!PS-Adobe-3.0\n%%Pages: 2\n0 0 5 5 rectfill showpage 0 0 9 9 rectfill showpage\n").unwrap();
    // No bounding box: a letter page; only the first page.
    assert_eq!(r.document.artboards[0].rect, Rect::new(0.0, 0.0, 612.0, 792.0));
    assert_eq!(objects(&r.document).len(), 1);
    assert!(r.warnings.iter().any(|w| w.contains("first of the file's 2 pages")), "{:?}", r.warnings);
}

/// #1552: a Type 42 font's glyph space is one unit an em, so its identity FontMatrix scaled to 12
/// sets 12 pt type (a Type 1's 0.001 matrix needs the 1000-unit space).
#[test]
fn type_42_fonts_set_type_at_their_size() {
    for (kind, matrix) in [(42, "[1 0 0 1 0 0]"), (1, "[0.001 0 0 0.001 0 0]")] {
        let body = format!(
            "/T 10 dict begin /FontName /T def /FontType {kind} def /FontMatrix {matrix} def /Encoding StandardEncoding def currentdict end /T exch definefont pop \
             /T findfont 12 scalefont setfont 10 20 moveto (Hi) show"
        );
        let r = read(&body);
        let NodeKind::Text(t) = &objects(&r.document)[0].kind else { panic!("{:?}", r.warnings) };
        let size = t.runs[0].style.size * t.xf.determinant().abs().sqrt();
        assert!((size - 12.0).abs() < 1e-6, "FontType {kind}: {size} pt");
    }
}

/// The encrypted part of a font program is skipped up to its `cleartomark` in the file it is in:
/// the program's own file, or a file being run (`cvx exec`), as Ghostscript's `eps2write` runs
/// each Type 1 font it embeds.
#[test]
fn embedded_font_programs_are_skipped() {
    let body = "/MyFont 10 dict begin /FontName /MyFont def /FontMatrix [0.001 0 0 0.001 0 0] def currentdict end currentfile eexec\n\
                0123456789abcdef garbage that is encrypted\n0000000000000000000000000000000000000000000000000000000000000000\ncleartomark\n\
                /MyFont findfont 10 scalefont setfont 10 10 moveto (x) show";
    for program in [body.to_string(), format!("currentfile 0 (endstream) /SubFileDecode filter cvx exec\n{body}\nendstream\n")] {
        let r = read(&program);
        let NodeKind::Text(t) = &objects(&r.document)[0].kind else { panic!("{program}: {:?}", r.warnings) };
        assert_eq!(t.runs[0].style.font_family, "My Font");
        assert!(program_warnings(&r.warnings).is_empty(), "{program}: {:?}", r.warnings);
    }
}

/// A document with what the writer writes in its own ways: gradients, type, an image with
/// transparent pixels, a clipping group, a spot colour, dashes.
fn rich_doc() -> Document {
    use craft_geom::{Affine, shapes};
    use vectorcraft_color::{Gradient, GradientGeom, GradientPaint, Swatch};
    use vectorcraft_doc::{Appearance, CharStyle, ImageBlob, ImageObject, TextObject};
    let mut d = Document::new(300.0, 200.0);
    let layer = d.layers[0].id;
    let add = |d: &mut Document, n: Node| d.insert(Some(layer), usize::MAX, n).unwrap();
    let solid = |r, g, b| Paint::solid(Color::rgb(r, g, b));
    let n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 60.0)),
        Appearance::basic(solid(1.0, 0.0, 0.0), solid(0.0, 0.0, 1.0), 4.0),
    );
    add(&mut d, n);
    for (kind, r) in [(GradientKind::Linear, Rect::new(110.0, 10.0, 190.0, 90.0)), (GradientKind::Radial, Rect::new(200.0, 10.0, 290.0, 90.0))] {
        let mut g = GradientPaint::new(Gradient { kind, ..Gradient::default() });
        g.geom = Some(GradientGeom::fit(kind, r, 0.0));
        let n = Node::path(d.alloc_id(), shapes::ellipse(r), Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0));
        add(&mut d, n);
    }
    let style = CharStyle { size: 30.0, fill: solid(0.0, 0.5, 0.0), stroke: Paint::None, ..CharStyle::default() };
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 120.0), "Type", style))));
    add(&mut d, n);
    let mut img = image::RgbaImage::new(8, 4);
    for (x, _, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba(if x < 4 { [0, 0, 255, 255] } else { [255, 200, 0, 255] });
    }
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    d.images.insert("pic".into(), ImageBlob::new("image/png", png));
    let im = ImageObject {
        key: "pic".into(),
        width: 8,
        height: 4,
        xf: Affine::new([10.0, 0.0, 0.0, 10.0, 110.0, 110.0]),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    add(&mut d, n);
    d.swatches.push(Swatch { name: "Spot".into(), paint: Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0)), global: true, spot: true });
    let spot = Paint::Solid { color: Color::cmyk(0.0, 0.5, 1.0, 0.0), swatch: Some("Spot".into()), tint: 1.0 };
    let mut clip = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(200.0, 110.0, 290.0, 190.0)), Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let mut inner = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(190.0, 100.0, 300.0, 150.0)), Appearance::basic(spot, Paint::None, 0.0));
    inner.appearance.items.push(AppearanceItem::Stroke({
        let mut st = vectorcraft_doc::StrokeLayer::new(solid(0.0, 0.0, 0.0), 2.0);
        st.dash = Some(vectorcraft_doc::Dash { pattern: vec![4.0, 2.0], offset: 0.0, align_corners: false });
        st
    }));
    let g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(inner)], clip: true });
    add(&mut d, g);
    d
}

#[test]
fn the_writers_output_reads_back_looking_the_same() {
    let d = rich_doc();
    let r = d.artboards[0].rect;
    let mut renderer = vectorcraft_render::Renderer::new();
    let want = renderer.render_region(&d, r, 1.0, true);
    for level in [Level::Three, Level::Two] {
        let o = EpsOptions { region: r, origin: Point::new(r.x0, r.y1), preview: Preview::None, level, ..EpsOptions::default() };
        let back = import(&crate::export(&d, &o, None, None).unwrap().bytes).unwrap();
        assert!(back.warnings.is_empty(), "{level:?}: {:?}", back.warnings);
        assert!(back.document.swatch("Spot").is_some_and(|s| s.spot), "{level:?}");
        let got = renderer.render_region(&back.document, back.document.artboards[0].rect, 1.0, true);
        assert_eq!((got.width, got.height), (want.width, want.height));
        // Pixels that differ visibly: anti-aliased edges, gradient steps at level 2.
        let off = want.pixels.chunks(4).zip(got.pixels.chunks(4)).filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 48)).count();
        assert!(off * 100 < want.pixels.len() / 4, "{level:?}: {off} pixels differ");
    }
}

#[test]
fn device_settings_are_accepted_and_change_nothing() {
    let r = read(
        "currentscreen setscreen currenttransfer settransfer currentcolortransfer setcolortransfer currenthalftone sethalftone \
         currentblackgeneration setblackgeneration currentundercolorremoval setundercolorremoval 1 setflat true setstrokeadjust \
         << /PageSize [100 100] >> setpagedevice 1000 setcachelimit mark 1 2 setucacheparams ucache /StandardEncoding findencoding pop \
         0 0 5 5 rectfill",
    );
    assert_eq!(objects(&r.document).len(), 1, "{:?}", r.warnings);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

/// Check that `body` draws one square, blue: it sets blue when what it checks holds, else red.
/// `warnings` without the notes naming fonts that aren't available: which those are depends on the
/// fonts installed where the tests run, not on the program.
pub(super) fn program_warnings(warnings: &[String]) -> Vec<&String> {
    warnings.iter().filter(|w| !vectorcraft_text::UnavailableFonts::is_note(w)).collect()
}

fn blue(body: &str) {
    let r = read(&format!("{body} 10 10 80 80 rectfill"));
    let o = objects(&r.document);
    assert_eq!(o.len(), 1, "{body}: {:?}", r.warnings);
    assert_eq!(fill(&o[0]), Some(&Paint::solid(Color::rgb(0.0, 0.0, 1.0))), "{body}");
    assert!(program_warnings(&r.warnings).is_empty(), "{body}: {:?}", r.warnings);
}

/// Check that PostScript `cond` leaves `true`.
pub(super) fn check(cond: &str) {
    blue(&format!("{cond} {{ 0 0 1 setrgbcolor }} {{ 1 0 0 setrgbcolor }} ifelse"));
}

/// #3547: a line before counted metadata ends in CR/LF. Leaving LF unread shifts the
/// metadata by one byte and makes its final `>` look like PostScript instead of data.
#[test]
fn readline_keeps_counted_metadata_aligned_for_every_line_ending() {
    let tiff = crate::tiff::encode(&Raster { width: 4, height: 4, rgba: [0, 128, 0, 255].repeat(16) }, false, false).unwrap();
    for eol in ["\n", "\r", "\r\n"] {
        let ps = eps(&format!(
            "/consume {{ currentfile 80 string readline pop pop currentfile 4 string readstring pop pop }} bind def\n\
             consume\nheader{eol}<x/>\n0 0 1 setrgbcolor 10 20 30 40 rectfill"
        ));
        for bytes in [ps.clone(), crate::dos_eps(&ps, &tiff).unwrap()] {
            let r = import(&bytes).unwrap();
            assert!(!r.preview, "valid art must not become the low-resolution TIFF preview");
            assert!(r.warnings.is_empty(), "{eol:?}: {:?}", r.warnings);
            let art = objects(&r.document);
            assert_eq!(art.len(), 1);
            assert!(matches!(art[0].kind, NodeKind::Path { .. }));
            assert_eq!(fill(&art[0]), Some(&Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
        }
    }
}

/// CR/LF is one terminator in buffered and decoded streams too; lone CR never consumes
/// the next payload byte, EOF is safe, and ordinary `readstring` preserves binary CR/LF.
#[test]
fn readline_streams_preserve_the_next_payload_byte() {
    for eol in ["\n", "\r", "\r\n"] {
        let bytes = format!("header{eol}XY");
        let hex: String = bytes.bytes().map(|b| format!("{b:02x}")).collect();
        for source in [format!("<{hex}> /ReusableStreamDecode filter"), format!("({hex}>) /ASCIIHexDecode filter")] {
            check(&format!(
                "/f {source} def f 32 string readline exch (header) eq and \
                 f 2 string readstring exch (XY) eq and and"
            ));
        }
    }
    check("/f <6865616465720d> /ReusableStreamDecode filter def f 32 string readline exch (header) eq and f read not and");
    check("/f <0d0a5859> /ReusableStreamDecode filter def f 4 string readstring exch <0d0a5859> eq and");
}

#[test]
fn the_generic_category_defines_new_categories() {
    // #234: the reference app's prolog.
    blue("/Generic /Category findresource pop 0 0 1 setrgbcolor");
    blue(
        "[/CSA /Gradient /Procedure] { /Generic /Category findresource dup length dict copy /Category defineresource pop } forall 0 0 1 setrgbcolor",
    );
    let define = "[/CSA /Gradient] { /Generic /Category findresource dup length dict copy /Category defineresource pop } forall \
                  /G1 << /Kind 7 >> /Gradient defineresource pop";
    check(&format!("{define} /G1 /Gradient findresource /Kind get 7 eq"));
    check(&format!("{define} /Gradient /Category resourcestatus {{ pop pop true }} {{ false }} ifelse"));
    check(&format!("{define} /G1 /Gradient resourcestatus {{ pop pop true }} {{ false }} ifelse"));
    check(&format!("{define} /G1 /Gradient undefineresource /G1 /Gradient resourcestatus not"));
    check(&format!("{define} {{ /G2 /Gradient findresource }} stopped"));
    // Unknown categories aren't instances of Category; a category is a dictionary.
    check("/Nonsense /Category resourcestatus not");
    check("{ /Nonsense /Category findresource } stopped");
    check("{ /X 5 /Category defineresource } stopped");
}

/// The standard encodings are instances of the Encoding category, the same arrays as the names in
/// `systemdict` (PLRM 3rd ed., §3.9.2 and `findencoding`, <https://www.adobe.com/jp/print/postscript/pdfs/PLRM.pdf>).
/// Ghostscript's `eps2write` finds `StandardEncoding` that way for the fonts it embeds.
#[test]
fn the_standard_encodings_are_encoding_resources() {
    check("/StandardEncoding /Encoding findresource StandardEncoding eq");
    check("/ISOLatin1Encoding /Encoding findresource ISOLatin1Encoding eq");
    check("/StandardEncoding /Encoding resourcestatus { pop pop true } { false } ifelse");
    check("{ /Nope /Encoding findresource } stopped");
}

#[test]
fn clipsave_and_cliprestore_bring_the_clip_back() {
    // #234.
    blue("clipsave 0 0 50 50 rectclip cliprestore 0 0 1 setrgbcolor");
    // The fill after cliprestore covers the whole square, unclipped.
    let r = read("clipsave 0 0 50 50 rectclip 1 0 0 setrgbcolor 0 0 10 10 rectfill cliprestore 0 0 1 setrgbcolor 10 10 80 80 rectfill");
    let o = objects(&r.document);
    assert_eq!(o.len(), 2, "{:?}", r.warnings);
    assert!(matches!(o[0].kind, NodeKind::Group { clip: true, .. }), "{:?}", o[0].kind);
    assert!(matches!(o[1].kind, NodeKind::Path { clipping: false, .. }), "{:?}", o[1].kind);
    assert!(near(bounds(&o[1]), Rect::new(10.0, 10.0, 90.0, 90.0)), "{:?}", bounds(&o[1]));
    // Nested, leaving the rest of the graphics state alone.
    let r = read(
        "0 0 60 60 rectclip clipsave 0 0 20 20 rectclip clipsave 0 0 5 5 rectclip cliprestore 0 1 0 setrgbcolor cliprestore \
         10 10 80 80 rectfill",
    );
    let NodeKind::Group { children, clip: true } = &objects(&r.document)[0].kind else { panic!("{:?}", r.warnings) };
    assert!(near(bounds(&children[0]), Rect::new(0.0, 40.0, 60.0, 100.0)), "{:?}", bounds(&children[0]));
    assert_eq!(fill(&children[1]), Some(&Paint::solid(Color::rgb(0.0, 1.0, 0.0))));
    // grestore undoes the clipsaves after its gsave; cliprestore with nothing saved does nothing.
    let o = objects(&read("cliprestore gsave clipsave 0 0 50 50 rectclip grestore cliprestore 10 10 80 80 rectfill").document);
    assert!(matches!(o[0].kind, NodeKind::Path { .. }), "{:?}", o[0].kind);
}

/// `clipsave` and `gsave` each keep up to 1,000 saved states. One more is a limit error: the
/// square drawn before it stays, and the one after it is left out.
#[test]
fn clipsave_and_gsave_stop_at_a_thousand_saved_states() {
    for (op, why) in [("clipsave", "too many saved clips"), ("gsave", "too many saved graphics states")] {
        let r = read(&format!("0 0 10 10 rectfill 1000 {{ {op} }} repeat 20 20 10 10 rectfill"));
        assert_eq!(objects(&r.document).len(), 2, "{op}: {:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| w.contains(why)), "{op}: {:?}", r.warnings);
        let r = read(&format!("0 0 10 10 rectfill 1001 {{ {op} }} repeat 20 20 10 10 rectfill"));
        assert_eq!(objects(&r.document).len(), 1, "{op}: {:?}", r.warnings);
        assert!(r.warnings.first().is_some_and(|w| w.contains(why)), "{op}: {:?}", r.warnings);
    }
}

#[test]
fn languagelevel_is_an_integer_and_runs() {
    // #234.
    blue(
        "/Level2? systemdict /languagelevel known dup { pop systemdict /languagelevel get 2 ge } if def \
         Level2? { 0 0 1 setrgbcolor } { 1 0 0 setrgbcolor } ifelse",
    );
    check("languagelevel 3 eq");
    check("{ languagelevel } bind exec 3 eq");
}

/// `true`, `false` and `null` are values in systemdict too (PLRM 3rd ed., §8.2), so what `get` and
/// `load` find is a boolean or null rather than an operator, and a bound procedure still pushes it.
#[test]
fn true_false_and_null_are_values_in_systemdict() {
    check("systemdict /true get type /booleantype eq /true load and");
    check("/false load not systemdict /false get not and");
    check("/null load null eq systemdict /null get type /nulltype eq and");
    check("{ true false null } bind exec null eq exch not and and");
}

/// `version`, `product`, `revision` and `serialnumber` are values in systemdict, and statusdict
/// has `product` and `revision` with the same values (PLRM 3rd ed., §8.2 and §A.2.5; PostScript
/// Language Reference Supplement for versions 3010 and 3011, §6.2).
#[test]
fn the_product_and_version_are_values_in_systemdict_and_statusdict() {
    check("systemdict /version get version eq systemdict /version get cvr 47.1 gt and");
    check("systemdict /revision get revision eq revision type /integertype eq and");
    check("systemdict /serialnumber get serialnumber eq serialnumber type /integertype eq and");
    check("systemdict /product get product eq product type /stringtype eq and product length 0 gt and");
    check("statusdict /product known statusdict /product get product eq and");
    check("statusdict /revision known statusdict /revision get revision eq and");
    check("statusdict begin product revision end systemdict /revision get eq exch systemdict /product get eq and");
    // Run from a bound procedure, or from what `load` or `get` found.
    check("{ version cvr } bind exec 47.1 gt statusdict /product get exec product eq and");
    // A program may keep its own product there.
    check("statusdict /product (Example) put statusdict /product get (Example) eq product (Example) ne and");
}

/// The interpreter's own strings are read-only (PLRM 3rd ed., `product` in §8.2): every operator
/// that writes into a string refuses them with `invalidaccess`, through any dictionary or interval,
/// and later reads find them unchanged. A copy a program makes of them stays writable.
#[test]
fn the_product_and_version_strings_are_read_only() {
    for s in ["product", "version", "statusdict /product get", "systemdict /version get", "product 1 2 getinterval", "/product load"] {
        for write in [
            "0 88 put",
            "0 (X) putinterval",
            "(X) exch copy",
            "7 exch cvs",
            "7 10 3 -1 roll cvrs",
            "(X) /ReusableStreamDecode filter exch readstring",
            "(58) /ReusableStreamDecode filter exch readhexstring",
            "(X\n) /ReusableStreamDecode filter exch readline",
            "(*) exch { pop } exch /Category resourceforall",
        ] {
            // Not caught, the error stops the file with its name and the operator: the last one of `write`.
            let op = write.rsplit(' ').next().unwrap();
            let err = import(&eps(&format!("{s} {write}"))).unwrap_err();
            assert!(err.contains(&format!("invalidaccess in `{op}`")), "{s} {write}: {err}");
            check(&format!(
                "/before {s} dup length string copy def mark {{ {s} {write} }} stopped /refused exch def cleartomark refused {s} before eq and"
            ));
        }
        check(&format!("{s} wcheck not {s} rcheck and {s} dup length string copy wcheck and"));
        check(&format!("/s {s} dup length string copy def s 0 88 put s 0 get 88 eq"));
    }
    // A refused read leaves the file where it was: its first byte comes next.
    for read in ["readstring", "readhexstring", "readline"] {
        check(&format!("/f (58\n) /ReusableStreamDecode filter def mark {{ f product {read} }} stopped cleartomark f read pop 53 eq"));
    }
}

#[test]
fn intervals_share_their_arrays_and_strings() {
    // #234: astore into a subarray stores into the array.
    blue("/a 4 array def 1 2 a 0 2 getinterval astore pop a 0 get 1 eq { 0 0 1 setrgbcolor } { 1 0 0 setrgbcolor } ifelse");
    // put, putinterval and copy into an interval; an interval of an interval.
    check("/a [0 0 0 0 0] def a 1 3 getinterval 1 2 getinterval 0 7 put a 2 get 7 eq");
    check("/a [0 0 0 0] def a 2 2 getinterval 0 [8 9] putinterval a 3 get 9 eq");
    check("/a [0 0 0 0] def [5 6] a 1 2 getinterval copy pop a 2 get 6 eq");
    check("/s (abcd) def s 1 2 getinterval 0 (XY) putinterval s (aXYd) eq");
    check("/s (abcd) def s 2 1 getinterval 0 90 put s (abZd) eq");
    check("/s 8 string def 42 s 2 6 getinterval cvs pop s 2 2 getinterval (42) eq");
    // The same interval is the same object; another one is not.
    check("/a 4 array def a 0 2 getinterval a 0 2 getinterval eq");
    check("/a 4 array def a 0 2 getinterval a 0 3 getinterval ne a 0 2 getinterval a 1 2 getinterval ne and");
    // Reads and writes stay inside the interval.
    check("/a [1 2 3 4] def { a 1 2 getinterval 2 get } stopped { a 1 2 getinterval 2 0 put } stopped and");
    check("/a [1 2 3 4] def a 1 2 getinterval length 2 eq a 1 2 getinterval aload pop 3 eq exch 2 eq and and");
    check("/n 0 def [1 2 3 4] 1 2 getinterval { n add /n exch def } forall n 5 eq");
    // A procedure from an interval runs only its part.
    check("{ 1 2 3 } 1 2 getinterval cvx exec add 5 eq");
    // The prolog's stack save: the operands into part of one array, and back.
    check(
        "/stk 10 array def /lev 3 array def 1 2 3 count dup lev exch 0 exch put stk exch 0 exch getinterval astore pop \
         clear stk 0 lev 0 get getinterval aload pop add add 6 eq",
    );
}

/// `cvs` writes the text of each kind of object (PLRM 3rd ed., `cvs`): a real keeps a decimal
/// point, booleans, names and operators their names, other objects `--nostringval--`. `cvrs`
/// writes a number in a radix from 2 to 36 with uppercase digits, a negative one as its 32-bit
/// two's complement, and refuses any other radix.
#[test]
fn cvs_and_cvrs_write_the_text_of_each_kind() {
    check("/s 16 string def 3.0 s cvs (3.0) eq");
    check("/s 16 string def 2.5 s cvs (2.5) eq");
    check("/s 16 string def true s cvs (true) eq");
    check("/s 16 string def /abc s cvs (abc) eq");
    check("/s 16 string def /add load s cvs (add) eq");
    check("/s 16 string def [1] s cvs (--nostringval--) eq");
    check("/s 16 string def 255 16 s cvrs (FF) eq");
    check("/s 16 string def 10 2 s cvrs (1010) eq");
    check("/s 16 string def 0 2 s cvrs (0) eq");
    check("/s 16 string def -1 16 s cvrs (FFFFFFFF) eq");
    check("/s 16 string def { 10 1 s cvrs } stopped { 10 37 s cvrs } stopped and");
}

#[test]
fn resourceforall_enumerates_matching_names() {
    // #234.
    blue("(*) { pop } 128 string /Category resourceforall 0 0 1 setrgbcolor");
    let count = |template: &str| format!("/n 0 def ({template}) {{ pop /n n 1 add def }} 128 string /Form resourceforall n");
    let define = "[/Foo /Fop /Bar /F*x] { 1 dict /Form defineresource pop } forall";
    check(&format!("{define} {} 4 eq", count("*")));
    check(&format!("{define} {} 2 eq", count("Fo?")));
    check(&format!("{define} {} 3 eq", count("F*")));
    check(&format!("{define} {} 1 eq", count("F\\\\*x")));
    check(&format!("{define} {} 0 eq", count("Q*")));
    check(&format!("{define} {} 1 eq", count("*a*")));
    // Each name is copied into the scratch string; exit stops.
    check(&format!("{define} /last () def (B*) {{ dup length string copy /last exch def }} 8 string /Form resourceforall last (Bar) eq"));
    check(&format!("{define} /n 0 def (*) {{ pop /n n 1 add def exit }} 8 string /Form resourceforall n 1 eq"));
    // A scratch string too small for the names, as the prolog probes it.
    check(&format!("{define} {{ (*) {{ pop }} 2 string /Form resourceforall }} stopped"));
    check("/n 0 def (Gen*) { pop /n n 1 add def } 16 string /Category resourceforall n 1 eq");
}

#[test]
fn the_standard_dictionaries_are_dictionaries_in_systemdict() {
    // The reference app's EPS prolog looks them up by name rather than running them.
    check("systemdict /userdict get type /dicttype eq");
    check("/globaldict where { /globaldict get begin currentdict globaldict eq end } { false } ifelse");
    check("systemdict /systemdict get systemdict eq systemdict /statusdict known and");
    check("userdict /x 5 put systemdict /userdict get /x get 5 eq");
    check("/errordict load /handleerror known errordict $error eq and");
    check("SharedFontDirectory type /dicttype eq");
}

/// A key may be any object but null (PLRM 3rd ed., §3.3.9, <https://www.adobe.com/jp/print/postscript/pdfs/PLRM.pdf>),
/// so `known` answers for every other key.
/// Ghostscript's `eps2write` looks an inline image's filter up in a dictionary of abbreviations,
/// and the filter may be an array of them.
#[test]
fn known_answers_false_for_keys_no_dictionary_holds() {
    check("<< /A85 /ASCII85Decode >> [ /A85 /LZW ] known not");
    check("1 dict 1 dict known not 1 dict 1.5 known not and 1 dict mark known not and");
    check("<< /A85 /ASCII85Decode >> /A85 known << 1 2 >> 1.0 known and");
    check("{ 1 dict null known } stopped");
}

/// `cvi` and `cvr` read a string as the PostScript syntax reads a number (PLRM 3rd ed., chapter
/// 8), radix numbers included: prologs turn a name's `#20` escape back into its character with
/// `(16#20) cvi`.
#[test]
fn cvi_and_cvr_read_radix_numbers() {
    check("(16#20) cvi 32 eq (8#17) cvi 15 eq and ( 2#101 ) cvi 5 eq and (36#Z) cvi 35 eq and");
    check("(16#ff) cvr 255 eq (3.7) cvi 3 eq and (-2.5e1) cvr -25 eq and (12) cvr 12 eq and");
    check("{ (16#zz) cvi } stopped { (inf) cvr } stopped and { (16#-1) cvi } stopped and { () cvi } stopped and");
    // A name's escapes, as a prolog undoes them for a spot colour named `PANTONE 300 C`.
    check("(PANTONE#20300) dup 7 3 getinterval (16#--) dup 3 4 -1 roll 1 2 getinterval putinterval cvi 32 eq exch pop");
}

#[test]
fn dictstack_and_internaldict_answer() {
    check("10 array dictstack length countdictstack eq");
    check("userdict begin 10 array dictstack dup length 1 sub get userdict eq end");
    check("{ 1 array dictstack } stopped");
    check("1183615869 internaldict /k 1 put 1183615869 internaldict /k get 1 eq");
    check("currentsystemparams /MaxPatternCache get type /integertype eq");
    check("<< /MaxPatternItem currentsystemparams /MaxPatternCache get >> setuserparams currentuserparams /MaxFontItem known");
}

/// `bind` makes the procedures it goes into read-only and leaves read-only procedures alone (PLRM
/// 3rd ed., `bind` in chapter 8), so a later `bind` of a procedure holding one doesn't turn a name
/// it kept into an operator defined since: here `M` stays the procedure's own variable, as in the
/// prologs that keep `M` for `setmiterlimit` and also as the name of a variable.
#[test]
fn bind_leaves_procedures_it_already_bound_alone() {
    let get = "/Get { 4 dict begin /M 7 def { M } exec end } bind def /M /setmiterlimit load def";
    check(&format!("{get} /Outer {{ //Get exec }} bind def Outer 7 eq"));
    // Nor does it go into one made read-only.
    check("/I { M } readonly def /P { //I exec } def /M /setmiterlimit load def /P load bind pop /M 3 def P 3 eq");
    check("/P { M } readonly def /M /setmiterlimit load def /P load bind pop /M 3 def P 3 eq");
    // A procedure bound on its own is still bound again (only those inside are read-only).
    check("/P { M } bind def /M /setmiterlimit load def /P load bind 0 get type /operatortype eq");
}

#[test]
fn an_executable_filter_runs_its_data_as_a_program() {
    // A string run as a program through a filter (0 and an empty string set no end of data).
    check("(1 2 add) 0 () /SubFileDecode filter cvx exec 3 eq");
    check("(1 2 add) 0 () /SubFileDecode filter dup xcheck not exch cvx xcheck and");
    check("(abcd) 2 () /SubFileDecode filter 8 string readstring pop (ab) eq");
    check("{ (1 add) 0 () /SubFileDecode filter cvx exec } stopped");
    // The data following it in the file: `74727565` is `true`.
    check("currentfile /ASCIIHexDecode filter cvx exec 74727565>");
    // A literal file is only pushed.
    check("(1 2 add) 0 () /SubFileDecode filter exec type /filetype eq");
}

/// `SubFileDecode`'s count is how many bytes (or end strings) to pass, not an allocation: a count
/// past the 4 MiB cap on allocations (a long content stream's `/Length`) is read, and only the data
/// there passes through.
#[test]
fn subfile_counts_past_the_allocation_cap_are_read() {
    check("(1 2 add) 6000000 () /SubFileDecode filter cvx exec 3 eq");
    check("(1 2 add) 5000000 (x) /SubFileDecode filter cvx exec 3 eq");
    check("(abcd) 7000000 () /SubFileDecode filter 8 string readstring pop (abcd) eq");
    check("{ (1) -1 () /SubFileDecode filter } stopped");
}

#[test]
fn flushfile_skips_the_data_of_a_filter() {
    // Metadata that isn't PostScript, skipped up to its end marker.
    blue("currentfile 0 (%%EndPacket) /SubFileDecode filter flushfile\n<?xml version=\"1.0\"?><x a=\"(\"/>\n%%EndPacket\n0 0 1 setrgbcolor");
}

/// The end of ASCII85 data, `~>`, may have white space between its two characters, as when a writer
/// breaks its line there: the program goes on right after it, not after the next `~>` in the file
/// (#13948). Anything else between them is damage, not an end.
#[test]
fn ascii85_data_ends_at_an_end_split_by_white_space() {
    for gap in ["", "\n", "\r", "\r\n", " \t\x0c\n\n "] {
        // Read for its bytes, then the art after it, up to a second block with its end on one line.
        check(&format!(
            "/f currentfile /ASCII85Decode filter def f 9 string readstring\n!!*-'~{gap}>\n\
             not exch <00010203> eq and /ok exch def\n\
             currentfile /ASCII85Decode filter flushfile\n!!*-'~>\nok"
        ));
        // Skipped, in a file being run.
        check(&format!(
            "/ok false def currentfile 0 (endstream) /SubFileDecode filter cvx exec\n\
             currentfile /ASCII85Decode filter flushfile\n!!*-'~{gap}>\n/ok true def\nendstream\nok"
        ));
    }
    check("{ (!!*-'~\nx>) /ASCII85Decode filter 9 string readstring } stopped");
}

/// Executable files are untrusted programs too: running one inside itself stops at the nesting
/// limit, and the program's own file runs once. Type laid out in a loop (`cshow` on a long
/// string, `stringwidth` in `loop`) counts against the operation budget like the loop itself.
#[test]
fn hostile_executable_files_and_type_loops_are_refused() {
    let refused = |body: &str, why: &str| {
        let e = import(&eps(body)).err().unwrap_or_default();
        assert!(e.contains(why), "{body}: {e}");
    };
    refused("/p { (p) 0 () /SubFileDecode filter cvx exec } def p", "too deeply");
    refused("/p { (p) 0 () /SubFileDecode filter cvx exec } def { p } stopped pop p", "too deeply");
    refused("/a { (b) 0 () /SubFileDecode filter cvx exec } def /b { (a) 0 () /SubFileDecode filter cvx exec } def a", "too deeply");
    refused("/Helvetica findfont 10 scalefont setfont { pop pop pop } 1000000 string cshow", "too long");
    // The program's own file, made executable, is already running.
    blue("currentfile cvx exec currentfile flushfile 0 0 1 setrgbcolor");
}

/// How long [`read_soon`] and [`read_counting_tilings`] wait, in seconds: a guard against a read
/// that never ends. The budgets, limits and counts each test names decide what it checks.
const NEVER_ENDS: u64 = 300;

/// Reads `body` as [`read`] does, on a thread of its own, and fails the test when reading has not
/// finished after [`NEVER_ENDS`] seconds.
fn read_soon(body: &str) -> crate::Imported {
    read_within(body, NEVER_ENDS)
}

/// Reads `body` as [`read`] does, on a thread of its own, and fails the test when reading takes
/// more than `secs` seconds.
fn read_within(body: &str, secs: u64) -> crate::Imported {
    read_counting(body, secs).0
}

/// [`read_soon`], with how many patterns the tiling pattern lookups compared while reading.
fn read_counting_tilings(body: &str) -> (crate::Imported, u64) {
    let (read, compared, _) = read_counting(body, NEVER_ENDS);
    (read, compared)
}

/// [`read_within`], with how many patterns the tiling pattern lookups compared while reading, and
/// how many decoded bytes the measuring of images' data left out decoded. The reading thread
/// reads with this thread's data and operation limits ([`with_data_limit`], [`with_ops_limit`]).
fn read_counting(body: &str, secs: u64) -> (crate::Imported, u64, u64) {
    let (tx, rx) = std::sync::mpsc::channel();
    let ps = eps(body);
    let (data, ops) = (max_data(), max_ops());
    std::thread::spawn(move || {
        let read = with_ops_limit(ops, || with_data_limit(data, || import(&ps)));
        tx.send((read, tilings_compared(), measured())).ok()
    });
    let (read, compared, measured) =
        rx.recv_timeout(std::time::Duration::from_secs(secs)).unwrap_or_else(|_| panic!("reading {body} did not finish"));
    (read.unwrap(), compared, measured)
}

/// Runs the program of `body` in an interpreter of its own on the 100 × 100 page of [`eps`]'s
/// bounding box, and returns what `look` finds in the interpreter when the program has ended. It
/// does not read the file's comments or make a document. The test fails when the program stops on
/// an error.
pub(super) fn run_looking<T>(body: &str, look: fn(&Interp) -> T) -> T {
    let file = eps(body);
    let ps = super::program(&file).unwrap();
    let mut doc = Document::new(100.0, 100.0);
    doc.layers.clear();
    let page = craft_geom::Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
    let mut it = Interp::new(ps, GState::default(), Out::new(doc, page, Rect::new(0.0, 0.0, 100.0, 100.0)));
    assert!(it.run().is_ok(), "running {body} failed");
    let found = look(&it);
    it.release();
    found
}

/// Reads `body` after a square: the square stays, and the program runs out of the operation
/// budget. Running to the end of the budget can take over 20 s on a slow CI runner
/// (`search_in_a_loop_runs_out_of_the_budget` searches about 3 GB, 14 s on a fast desktop), so the
/// limit here only catches a program that never stops.
pub(super) fn runs_out_of_budget(body: &str) {
    runs_out_of_budget_measuring(body);
}

/// [`runs_out_of_budget`] → how many decoded bytes the measuring of images' data left out decoded.
pub(super) fn runs_out_of_budget_measuring(body: &str) -> u64 {
    let (r, _, measured) = read_counting(&format!("0 0 10 10 rectfill {body}"), NEVER_ENDS);
    assert_eq!(objects(&r.document).len(), 1, "{body}: {:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("the program runs too long")), "{body}: {:?}", r.warnings);
    measured
}

/// A large file that runs far more operations than a small one may, but only a few hundred for
/// each object it draws, reads to its end: the operation budget grows with the program's length.
#[test]
fn a_large_file_with_many_objects_reads_to_its_end() {
    let n = 200_000;
    let mut body = String::from(
        "/sq { 4 dict begin /y exch def /x exch def 0 1 200 { pop } for \
                                 x y moveto x 1 add y lineto x y 1 add lineto closepath fill end } def\n",
    );
    for i in 0..n {
        body.push_str(&format!("{} {} sq\n", i % 100, i / 2000));
    }
    let r = read_within(&body, 300);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(objects(&r.document).len(), n);
}

/// A loop of operators whose work grows with the path they make runs out of the operation budget
/// (PLRM 3rd ed., chapter 8): `arc` and `arct` with a huge radius, which make thousands of curve
/// segments, `strokepath` with a dash far finer than the line, dashes of length zero included, and
/// `rectfill` with an array of 2,000 rectangles.
#[test]
fn paths_made_in_a_loop_run_out_of_the_budget() {
    for body in [
        "{ newpath 0 0 2.2e18 0 1440 arc } loop",
        "{ newpath 0 0 moveto 1 0 1 1 1e30 arct } loop",
        "[1] 0 setdash { newpath 0 0 moveto 9900 0 lineto strokepath } loop",
        "[0 1] 0 setdash { newpath 0 0 moveto 9900 0 lineto strokepath } loop",
        "/a [ 0 1 1999 { pop 0 0 1 1 } for ] def nulldevice { a rectfill } loop",
    ] {
        runs_out_of_budget(body);
    }
}

/// A loop of operators that read or copy the whole current path or clip path runs out of the
/// operation budget (PLRM 3rd ed., chapter 8): `pathbbox`, `clip`, `clippath`, `shfill` (which
/// reads the clip path for the area it paints), `pathforall` (which copies the path before it runs
/// a procedure) and `setgstate`. `gstate` and `currentgstate` run out of memory first.
#[test]
fn paths_read_or_copied_in_a_loop_run_out_of_the_budget() {
    // 10,001 elements reaching 10,000,000 points to the right: what `shfill` paints in a clip of
    // them lies far outside the page and is left out.
    let path = "newpath 0 0 moveto 0 1 9999 { pop 1000 0 rlineto } for";
    let sh = "/sh << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 10 0] \
              /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> def";
    for body in [
        "{ pathbbox pop pop pop pop } loop",
        "{ clip } loop",
        "clip newpath { clippath } loop",
        "clip newpath { sh shfill } loop",
        "{ { pop pop exit } { } { } { } pathforall } loop",
        "/g gstate def { g setgstate } loop",
    ] {
        runs_out_of_budget(&format!("{sh} {path} {body}"));
    }
}

/// A loop of `uappend` on an encoded user path runs out of the operation budget (PLRM 3rd ed.,
/// section 4.6.2 and Table 4.3: each byte of the operator string is an operator, or a count of up
/// to 223 repeats of the next one): one that runs `ucache` millions of times, one of repeat counts
/// alone, and one with a long data array.
#[test]
fn encoded_user_paths_in_a_loop_run_out_of_the_budget() {
    for body in [
        // 100,000 pairs of a count of 223 repeats (byte 255) and `ucache` (byte 11): each
        // `uappend` runs `ucache` 22,300,000 times.
        "/s 200000 string def 0 2 199998 { dup s exch 255 put 1 add s exch 11 put } for /up [ [ ] s ] def",
        // 200,000 repeat counts and no operator.
        "/s 200000 string def 0 1 199999 { s exch 255 put } for /up [ [ ] s ] def",
        // A data array of 400,000 nulls and an empty operator string.
        "/up [ 400000 array () ] def",
    ] {
        runs_out_of_budget(&format!("{body} {{ up uappend }} loop"));
    }
}

/// `arc` raises its second angle by multiples of 360 until it is at least the first, and `arcn`
/// lowers it until it is at most the first (PLRM 3rd ed., `arc` and `arcn` in chapter 8), however
/// large the angles: the arc runs between the angles' remainders after whole turns and ends at
/// the second angle, the new current point.
#[test]
fn arcs_with_huge_angles_end_at_their_second_angle() {
    // `at(deg)` is the point at `deg` degrees on the circle of radius 10 around (50, 50), in
    // document space.
    let at = |deg: f64| Point::new(50.0 + 10.0 * deg.to_radians().cos(), 50.0 - 10.0 * deg.to_radians().sin());
    // Each program is listed with the remainders of its first and second angles after whole turns.
    for (body, first, second) in [
        ("50 50 10 1e18 0 arc", 280.0, 0.0),
        ("50 50 10 1e308 0 arc", 296.0, 0.0),
        ("50 50 10 0 1e18 arcn", 0.0, 280.0),
        ("50 50 10 0 1e308 arcn", 0.0, 296.0),
    ] {
        let r = read_soon(&format!("newpath {body} currentpoint stroke 1 1 rectfill"));
        let o = objects(&r.document);
        assert_eq!(o.len(), 2, "{body}: {:?}", r.warnings);
        // The arc lies within one quarter of the circle, so its endpoints span its bounds.
        let (a, b) = (at(first), at(second));
        assert!(near(bounds(&o[0]), Rect::from_points(a, b)), "{body}: {:?}", bounds(&o[0]));
        // The second object is the square drawn at the current point.
        assert!(near(bounds(&o[1]), Rect::new(b.x, b.y - 1.0, b.x + 1.0, b.y)), "{body}: {:?}", bounds(&o[1]));
    }
}

/// An axial shading's function is one function dictionary or an array of one for each color
/// component (PLRM 3rd ed., Table 4.13). One evaluation visits at most 257 functions, and past
/// that the shading raises `limitcheck`: when four levels of arrays each have 100 entries that all
/// refer to the same array of the level below (at the last level, the same function), one
/// evaluation would visit 101,010,101 functions. Each function visited also counts against the
/// operation budget.
#[test]
fn shading_functions_in_shared_arrays_stop_at_the_limits() {
    let axial = |function: &str| format!("<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function {function} >>");
    let f = "/f << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> def";
    // `a`: an array of `n` references to the function `f`.
    let array = |n: usize| format!("{f} /a {n} array def 0 1 {} {{ a exch f put }} for", n - 1);
    // Each level is an array of 100 references to the level below.
    let levels = "/l2 100 array def 0 1 99 { l2 exch a put } for /l3 100 array def 0 1 99 { l3 exch l2 put } for \
                  /l4 100 array def 0 1 99 { l4 exch l3 put } for";
    let limitcheck = |r: &crate::Imported| r.warnings.iter().any(|w| w.contains("limitcheck in `shfill`: Function"));
    let r = read_soon(&format!("0 0 10 10 rectfill {} {levels} {} shfill", array(100), axial("l4")));
    assert!(limitcheck(&r) && objects(&r.document).len() == 1, "{:?}", r.warnings);
    // 256 references are 257 functions for each sample, the most allowed; one more raises `limitcheck`.
    let r = read_soon(&format!("{} {} shfill", array(256), axial("a")));
    let o = objects(&r.document);
    assert!(r.warnings.is_empty() && matches!(fill(&o[0]), Some(Paint::Gradient(_))), "{:?}", r.warnings);
    let r = read_soon(&format!("0 0 10 10 rectfill {} {} shfill", array(257), axial("a")));
    assert!(limitcheck(&r) && objects(&r.document).len() == 1, "{:?}", r.warnings);
    // Each of these shadings visits 33 * 257 functions (33 samples), and 2000 of them count for
    // more than the operation budget.
    let r = read(&format!("{} /sh {} def 2000 {{ sh shfill }} repeat", array(256), axial("a")));
    assert!(r.warnings.iter().any(|w| w.contains("the program runs too long")), "{:?}", r.warnings);
}

/// Type only measured (`stringwidth`) or drawn as outlines (`charpath`) adds no type to the
/// document, so its font isn't named as one that shows in the fallback font.
#[test]
fn fonts_only_measured_or_outlined_are_not_named_as_missing() {
    let r = read("/Nowhere-Bold 12 selectfont (Hi) stringwidth pop pop newpath 10 10 moveto (Hi) true charpath fill 10 10 80 80 rectfill");
    assert!(!objects(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Text(_))));
    assert!(!r.warnings.iter().any(|w| vectorcraft_text::UnavailableFonts::is_note(w)), "{:?}", r.warnings);
}

#[test]
fn cshow_runs_its_procedure_for_each_character() {
    check("/n 0 def { pop pop pop /n n 1 add def } (abc) cshow n 3 eq");
    // Each call gets the character's code and width.
    check("/c 0 def { pop pop /c exch def } (A) cshow c 65 eq");
    check(
        "/Helvetica findfont 10 scalefont setfont /w 0 def { pop w add /w exch def pop } (ab) cshow \
         (ab) stringwidth pop w sub abs 0.001 lt",
    );
}

/// A `w` × `h` 8-bit palette TIFF with an alpha sample (`ExtraSamples` [1]), uncompressed in
/// strips of `per` rows, in either byte order, as the reference app writes its EPS previews:
/// pixel (x, y) is entry `(x + y) % 3` of a red, green, blue map, at alpha `12 x`.
fn palette_tiff(w: u16, h: u16, per: u16, big: bool) -> Vec<u8> {
    palette_tiff_with(w, h, per, big, &[])
}

/// [`palette_tiff`] with the short-valued fields `extra` (tag, value) added to its directory.
fn palette_tiff_with(w: u16, h: u16, per: u16, big: bool, extra: &[(u16, u16)]) -> Vec<u8> {
    let u16b = |v: u16| if big { v.to_be_bytes() } else { v.to_le_bytes() };
    let u32b = |v: u32| if big { v.to_be_bytes() } else { v.to_le_bytes() };
    // Shorts in an entry, left-justified.
    let shorts = |v: &[u16]| -> [u8; 4] {
        let mut f = [0; 4];
        for (i, s) in v.iter().enumerate() {
            f[2 * i..2 * i + 2].copy_from_slice(&u16b(*s));
        }
        f
    };
    let row = u32::from(w) * 2;
    let mut out = vec![];
    out.extend(if big { *b"MM\0*" } else { *b"II*\0" });
    out.extend([0; 4]);
    let data_at = out.len() as u32;
    for y in 0..h {
        for x in 0..w {
            out.extend([((x + y) % 3) as u8, (x * 12) as u8]);
        }
    }
    let map_at = out.len() as u32;
    for (c, full) in [0xFFFF, 0x8000, 0xFFFF].into_iter().enumerate() {
        for i in 0..256 {
            out.extend(u16b(if i == c { full } else { 0 }));
        }
    }
    let strips: Vec<u16> = (0..h.div_ceil(per)).collect();
    let offsets_at = out.len() as u32;
    for k in &strips {
        out.extend(u32b(data_at + u32::from(k * per) * row));
    }
    let counts_at = out.len() as u32;
    for k in &strips {
        out.extend(u32b(u32::from(per.min(h - k * per)) * row));
    }
    let ifd = out.len() as u32;
    out[4..8].copy_from_slice(&u32b(ifd));
    let n = strips.len() as u32;
    let mut entries = vec![
        (256, 3, 1, shorts(&[w])),
        (257, 3, 1, shorts(&[h])),
        (258, 3, 2, shorts(&[8, 8])),
        (259, 3, 1, shorts(&[1])),
        (262, 3, 1, shorts(&[3])),
        (273, 4, n, u32b(if n == 1 { data_at } else { offsets_at })),
        (277, 3, 1, shorts(&[2])),
        (278, 3, 1, shorts(&[per])),
        (279, 4, n, u32b(if n == 1 { u32::from(h) * row } else { counts_at })),
        (284, 3, 1, shorts(&[1])),
        (320, 3, 768, u32b(map_at)),
        (338, 3, 1, shorts(&[1])),
    ];
    entries.extend(extra.iter().map(|(tag, v)| (*tag, 3, 1, shorts(&[*v]))));
    entries.sort_by_key(|e| e.0);
    out.extend(u16b(entries.len() as u16));
    for (tag, kind, count, field) in entries {
        out.extend(u16b(tag));
        out.extend(u16b(kind));
        out.extend(u32b(count));
        out.extend(field);
    }
    out.extend([0; 4]);
    out
}

#[test]
fn a_palette_preview_with_alpha_is_placed() {
    // #234: the program fails, so the preview is placed.
    let ps = eps("0 0 1 setrgbcolor 10 10 80 80 rectfill frobnicate");
    for (big, per) in [(false, 5), (true, 5), (false, 10), (true, 3)] {
        let tiff = palette_tiff(20, 10, per, big);
        let r = import(&crate::dos_eps(&ps, &tiff).unwrap()).unwrap();
        assert!(r.preview, "{big} {per}");
        assert!(r.warnings[0].contains("preview"), "{:?}", r.warnings);
        let o = objects(&r.document);
        let NodeKind::Image(im) = &o[0].kind else { panic!("{:?}", o[0].kind) };
        assert_eq!((im.width, im.height), (20, 10));
        assert!(near(bounds(&o[0]), Rect::new(0.0, 0.0, 100.0, 100.0)));
        let png = craft_image_codecs::decode(&r.document.images[&im.key].bytes)
            .map(|__cimg| {
                let (__w, __h) = __cimg.dimensions();
                match (__cimg.layout(), __cimg.sample_type()) {
                    (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
                }
            })
            .unwrap()
            .to_rgba8();
        for (x, y) in [(0, 0), (1, 0), (2, 0), (19, 9), (7, 4), (3, 6)] {
            let [r, g, b] = [[255, 0, 0], [0, 128, 0], [0, 0, 255]][((x + y) % 3) as usize];
            assert_eq!(png.get_pixel(x, y).0, [r, g, b, (x * 12) as u8], "({x}, {y}) {big} {per}");
        }
    }
}

#[test]
fn a_palette_alpha_preview_with_multiple_directories_keeps_its_colors() {
    let ps = eps("0 0 1 setrgbcolor 10 10 80 80 rectfill frobnicate");
    let mut tiff = palette_tiff(20, 10, 5, false);

    let ifd = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
    let next_ifd = tiff.len() as u32;
    let next_ifd_at = tiff.len() - 4;
    tiff.extend_from_within(ifd..);
    tiff[next_ifd_at..next_ifd_at + 4].copy_from_slice(&next_ifd.to_le_bytes());

    let r = import(&crate::dos_eps(&ps, &tiff).unwrap()).unwrap();
    assert!(r.preview);
    let o = objects(&r.document);
    let NodeKind::Image(im) = &o[0].kind else { panic!("{:?}", o[0].kind) };
    assert_eq!((im.width, im.height), (20, 10));
    let png = craft_image_codecs::decode(&r.document.images[&im.key].bytes).unwrap();
    let png = image::RgbaImage::from_raw(png.width(), png.height(), png.to_rgba8()).unwrap();
    for (x, y) in [(0, 0), (1, 0), (2, 0), (19, 9), (7, 4), (3, 6)] {
        let [r, g, b] = [[255, 0, 0], [0, 128, 0], [0, 0, 255]][((x + y) % 3) as usize];
        assert_eq!(png.get_pixel(x, y).0, [r, g, b, (x * 12) as u8], "({x}, {y})");
    }
}

/// The placed preview of the EPS whose program fails and whose TIFF preview is `tiff`, as RGBA.
fn placed_preview(tiff: &[u8]) -> image::RgbaImage {
    let ps = eps("0 0 1 setrgbcolor 10 10 80 80 rectfill frobnicate");
    let r = import(&crate::dos_eps(&ps, tiff).unwrap()).unwrap();
    assert!(r.preview);
    assert_eq!(r.document.layers[0].extras().auto_layer_name, Some(1));
    let o = objects(&r.document);
    let NodeKind::Image(im) = &o[0].kind else { panic!("{:?}", o[0].kind) };
    let png = craft_image_codecs::decode(&r.document.images[&im.key].bytes).unwrap();
    image::RgbaImage::from_raw(png.width(), png.height(), png.to_rgba8()).unwrap()
}

/// The byte offset of the value field of `tag`'s entry in the little-endian directory at `ifd`.
fn entry_value_at(tiff: &[u8], ifd: usize, tag: u16) -> usize {
    let n = usize::from(u16::from_le_bytes(tiff[ifd..ifd + 2].try_into().unwrap()));
    (0..n).map(|i| ifd + 2 + 12 * i).find(|at| u16::from_le_bytes(tiff[*at..*at + 2].try_into().unwrap()) == tag).unwrap() + 8
}

#[test]
fn a_palette_alpha_preview_shows_the_page_the_decoder_opens() {
    // The first directory is a reduced-resolution copy (`NewSubfileType` 1) of the same size; the
    // page after it has the same indexes with a blue, red, green colormap.
    let mut tiff = palette_tiff_with(20, 10, 5, false, &[(254, 1)]);
    let ifd = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
    let len = 2 + 12 * usize::from(u16::from_le_bytes(tiff[ifd..ifd + 2].try_into().unwrap())) + 4;
    let map_at = tiff.len() as u32;
    for (c, full) in [0xFFFF_u16, 0x8000, 0xFFFF].into_iter().enumerate() {
        for i in 0..256 {
            tiff.extend((if i == (c + 1) % 3 { full } else { 0 }).to_le_bytes());
        }
    }
    let page = tiff.len();
    tiff.extend_from_within(ifd..ifd + len);
    tiff[ifd + len - 4..ifd + len].copy_from_slice(&(page as u32).to_le_bytes());
    let (map_field, kind_field) = (entry_value_at(&tiff, page, 320), entry_value_at(&tiff, page, 254));
    tiff[map_field..map_field + 4].copy_from_slice(&map_at.to_le_bytes());
    tiff[kind_field..kind_field + 2].copy_from_slice(&0_u16.to_le_bytes());

    let png = placed_preview(&tiff);
    assert_eq!(png.dimensions(), (20, 10));
    for (x, y) in [(0, 0), (1, 0), (2, 0), (19, 9), (7, 4), (3, 6)] {
        let [r, g, b] = [[0, 0, 255], [255, 0, 0], [0, 128, 0]][((x + y) % 3) as usize];
        assert_eq!(png.get_pixel(x, y).0, [r, g, b, (x * 12) as u8], "({x}, {y})");
    }
}

#[test]
fn a_palette_page_past_the_size_limits_leaves_the_first_directory() {
    // A 20 × 10 reduced-resolution palette copy (`NewSubfileType` 1) in one strip, then a page one
    // pixel wider than the decoder allows and one row high, its alpha unspecified (`ExtraSamples` 0).
    let mut tiff = palette_tiff_with(20, 10, 10, false, &[(254, 1)]);
    let ifd = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
    let len = 2 + 12 * usize::from(u16::from_le_bytes(tiff[ifd..ifd + 2].try_into().unwrap())) + 4;
    let wide = (1_u32 << 18) + 1;
    let data_at = tiff.len() as u32;
    tiff.resize(tiff.len() + 2 * wide as usize, 0);
    let page = tiff.len();
    tiff.extend_from_within(ifd..ifd + len);
    tiff[ifd + len - 4..ifd + len].copy_from_slice(&(page as u32).to_le_bytes());
    for (tag, kind, value) in [(254, 3_u16, 0), (256, 4, wide), (257, 3, 1), (273, 4, data_at), (278, 3, 1), (279, 4, 2 * wide), (338, 3, 0)] {
        let field = entry_value_at(&tiff, page, tag);
        tiff[field - 6..field - 4].copy_from_slice(&kind.to_le_bytes());
        tiff[field..field + 4].copy_from_slice(&value.to_le_bytes());
    }
    assert!(crate::tiff::palette_rgba(&tiff, Some(page), false).is_none());

    let png = placed_preview(&tiff);
    assert_eq!(png.dimensions(), (20, 10));
    for (x, y) in [(0, 0), (1, 0), (2, 0), (19, 9), (7, 4), (3, 6)] {
        let [r, g, b] = [[255, 0, 0], [0, 128, 0], [0, 0, 255]][((x + y) % 3) as usize];
        assert_eq!(png.get_pixel(x, y).0, [r, g, b, (x * 12) as u8], "({x}, {y})");
    }
}

#[test]
fn a_palette_alpha_preview_is_turned_upright_with_its_colors() {
    // Each orientation with its upright size; the image is 20 × 10 as stored.
    for (o, size) in [(2, (20, 10)), (3, (20, 10)), (6, (10, 20)), (8, (10, 20))] {
        let png = placed_preview(&palette_tiff_with(20, 10, 5, false, &[(274, o)]));
        assert_eq!(png.dimensions(), size, "{o}");
        for (x, y) in [(0, 0), (1, 0), (2, 0), (size.0 - 1, size.1 - 1), (7, 4), (3, 6)] {
            // The stored pixel upright (x, y) shows.
            let (sx, sy) = match o {
                2 => (19 - x, y),
                3 => (19 - x, 9 - y),
                6 => (y, 9 - x),
                _ => (19 - y, x),
            };
            let [r, g, b] = [[255, 0, 0], [0, 128, 0], [0, 0, 255]][((sx + sy) % 3) as usize];
            assert_eq!(png.get_pixel(x, y).0, [r, g, b, (sx * 12) as u8], "{o} ({x}, {y})");
        }
    }
}

/// `palette_tiff_with(20, 10, 5, false, ..)` with `Predictor` 2: each row's samples after its
/// first pixel stored as the difference from the pixel to their left.
fn differenced_palette_tiff() -> Vec<u8> {
    let mut tiff = palette_tiff_with(20, 10, 5, false, &[(317, 2)]);
    for y in 0..10 {
        let row = 8 + y * 40;
        for i in (2..40).rev() {
            tiff[row + i] = tiff[row + i].wrapping_sub(tiff[row + i - 2]);
        }
    }
    tiff
}

#[test]
fn a_differenced_palette_alpha_preview_is_left_to_the_shared_decoder() {
    // The stored differences are not read as palette indexes and alpha: the preview is what the
    // shared decoder makes of the page.
    let tiff = differenced_palette_tiff();
    let decoded = craft_image_codecs::decode(&tiff).unwrap();
    assert_eq!(placed_preview(&tiff).as_raw(), &decoded.to_rgba8());
    for predictor in [2, 3] {
        assert!(crate::tiff::palette_rgba(&palette_tiff_with(20, 10, 5, false, &[(317, predictor)]), None, false).is_none(), "{predictor}");
    }
    // A `Predictor` of 1 given twice is not the single value 1.
    let mut twice = palette_tiff_with(20, 10, 5, false, &[(317, 1)]);
    assert!(crate::tiff::palette_rgba(&twice, None, false).is_some());
    let ifd = u32::from_le_bytes(twice[4..8].try_into().unwrap()) as usize;
    let field = entry_value_at(&twice, ifd, 317);
    twice[field - 4..field].copy_from_slice(&2_u32.to_le_bytes());
    twice[field..field + 4].copy_from_slice(&[1, 0, 1, 0]);
    assert!(crate::tiff::palette_rgba(&twice, None, false).is_none());
}

#[test]
fn a_damaged_palette_preview_is_refused_without_panicking() {
    let tiff = palette_tiff(20, 10, 5, false);
    assert!(crate::tiff::palette_rgba(&tiff, None, false).is_some());
    // Cut anywhere before the last entry's value (the directory is at the end): nothing.
    for cut in 0..tiff.len() - 6 {
        assert!(crate::tiff::palette_rgba(&tiff[..cut], None, false).is_none(), "{cut}");
    }
    // Any byte changed: a picture or nothing.
    let variants = [palette_tiff(20, 10, 5, false), palette_tiff(20, 10, 5, true), differenced_palette_tiff()];
    for tiff in variants {
        for at in 0..tiff.len() {
            for v in [0, 1, 2, 0x7f, 0x80, 0xff] {
                let mut t = tiff.clone();
                t[at] = v;
                let _ = crate::tiff::palette_rgba(&t, None, false);
            }
        }
    }
    // A damaged preview of an unreadable program: the hard error.
    let ps = eps("frobnicate");
    for t in [&tiff[..tiff.len() / 2], b"II*\0garbage", &[0; 64]] {
        let e = import(&crate::dos_eps(&ps, t).unwrap()).unwrap_err();
        assert!(e.contains("can't be read"), "{e}");
    }
}

/// #3582: `search` in a loop on multi-megabyte strings, with a needle half as
/// long as the string that differs in its last byte, finish quickly and run out of the operation
/// budget.
#[test]
fn search_in_a_loop_runs_out_of_the_budget() {
    let make = "/h 4194304 string def /n 2097152 string def n 2097152 1 sub 1 put";
    runs_out_of_budget(&format!("{make} {{ h n search {{ pop pop pop }} {{ pop }} ifelse }} loop"));
}

/// #3584: operators that touch up to 4 MiB or 100,000 objects are charged for it, so a loop of them
/// runs out of the operation budget instead of keeping the importer busy for hours.
#[test]
fn big_operators_in_a_loop_run_out_of_the_budget() {
    let strings = "/a 4194304 string def /b 4194304 string def";
    for body in [
        format!("{strings} {{ a 0 b putinterval }} loop"),
        format!("{strings} {{ b a copy pop }} loop"),
        format!("{strings} {{ a b eq pop }} loop"),
        "99990 { 0 } repeat { 99990 1 roll } loop".to_string(),
        "mark 99990 { 0 } repeat { counttomark pop } loop".to_string(),
    ] {
        runs_out_of_budget(&body);
    }
}

/// A dictionary keeps a copy of a string it is given as a key, and the copies count against the
/// memory budget as the strings do: 300 keys of 4 MiB are over it.
#[test]
fn long_string_keys_count_against_the_memory_budget() {
    let r = read_soon("0 0 10 10 rectfill /s 4194304 string def 300 { 1 dict s 0 put } repeat");
    assert_eq!(objects(&r.document).len(), 1, "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("uses too much memory")), "{:?}", r.warnings);
}

/// #3568: an image dictionary with more data sources than colour components is a `rangecheck`.
#[test]
fn an_image_with_more_data_sources_than_components_is_refused() {
    let sources = "<80> ".repeat(64);
    let e = import(&eps(&format!(
        "/DeviceGray setcolorspace << /ImageType 1 /Width 64 /Height 64 /BitsPerComponent 8 /MultipleDataSources true \
         /ImageMatrix [64 0 0 64 0 0] /DataSource [{sources}] >> image"
    )))
    .unwrap_err();
    assert!(e.contains("rangecheck") && e.contains("DataSource"), "{e}");
}

/// #3568: every data source's plane is charged against the memory budget, not only the RGBA
/// output: two large four-source images together go over it.
#[test]
fn the_planes_of_multi_source_images_are_charged() {
    let image = "/DeviceCMYK setcolorspace << /ImageType 1 /Width 8192 /Height 8192 /BitsPerComponent 8 \
                 /MultipleDataSources true /ImageMatrix [8192 0 0 8192 0 0] /DataSource [<80> <80> <80> <80>] >> image\n";
    let r = import(&eps(&image.repeat(2))).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("too much memory")), "{:?}", r.warnings);
}

/// The planes an image is decoded from, and the decoder's copies of the strings a procedure gives
/// to fill them, stop counting against the memory budget once the image is decoded: they are freed
/// then. A procedure that hands back one large buffer for every image (1 MiB here, for a one-pixel
/// image) charged the whole buffer each time, and a file of many images came in as its preview.
#[test]
fn an_images_transient_data_is_not_charged_after_it() {
    let body = "/buf 1048576 string def\n1100 { 1 1 8 [1 0 0 1 0 0] { buf } image } repeat\n";
    let r = import(&eps(body)).unwrap();
    assert!(!r.warnings.iter().any(|w| w.contains("too much memory")), "{:?}", r.warnings);
    let mut images = 0;
    r.document.walk(|n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
    assert_eq!(images, 1100);
}

/// What a data source procedure allocates stays counted, whatever image it fills: a procedure
/// that keeps each new string (in an array here) still runs into the memory budget, however small
/// the images it fills are.
#[test]
fn strings_a_data_source_keeps_stay_charged() {
    let body = "/keep 1100 array def /i 0 def\n\
        1100 { 1 1 8 [1 0 0 1 0 0] { keep i 1048576 string put keep i get /i i 1 add def } image } repeat\n";
    let r = import(&eps(body)).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("too much memory")), "{:?}", r.warnings);
}

/// #3568: a single sample plane over the data limit is refused.
#[test]
fn an_oversized_image_plane_is_refused() {
    let e = import(&eps("/DeviceCMYK setcolorspace << /ImageType 1 /Width 8192 /Height 8192 /BitsPerComponent 16 \
         /ImageMatrix [8192 0 0 8192 0 0] /DataSource <80> >> image"))
    .unwrap_err();
    assert!(e.contains("too large"), "{e}");
}

/// Graphics states kept with `gstate` or `currentgstate` each hold a copy of the current path, and
/// the copies count against the memory budget as `gsave` does.
#[test]
fn stored_graphics_states_use_up_the_memory_budget() {
    let path = "newpath 0 0 moveto 0 1 1000000 { pop 1 0 rlineto } for";
    for body in ["30 { gstate } repeat", "30 { 0 currentgstate } repeat"] {
        let r = read_soon(&format!("0 0 10 10 rectfill {path} {body}"));
        assert!(r.warnings.iter().any(|w| w.contains("uses too much memory")), "{body}: {:?}", r.warnings);
    }
}

/// `bitshift` by the most negative integer shifts right by everything, not a negation overflow.
#[test]
fn bitshift_by_the_most_negative_integer_does_not_panic() {
    let r = read("0 0 10 10 rectfill 1 -9223372036854775808 bitshift pop -1 -9223372036854775808 bitshift pop");
    assert_eq!(objects(&r.document).len(), 1, "{:?}", r.warnings);
}

/// PostScript `bitshift` performs a logical (zero-filling) shift and yields 0 when the magnitude
/// meets or exceeds the integer width (PLRM 3rd ed., p. 534).
#[test]
fn bitshift_is_logical_and_zeroes_out_of_range_shifts() {
    let cases = [
        ("7 3 bitshift 56 eq", "left shift"),
        ("142 -3 bitshift 17 eq", "positive right shift"),
        ("1 0 bitshift 1 eq", "zero shift"),
        ("-1 -1 bitshift 9223372036854775807 eq", "logical zero-fill right shift on negative value"),
        ("1 64 bitshift 0 eq", "left shift by width zeroes"),
        ("-1 64 bitshift 0 eq", "left shift of negative by width zeroes"),
        ("1 -64 bitshift 0 eq", "right shift by width zeroes"),
        ("-1 -64 bitshift 0 eq", "right shift of negative by width zeroes"),
        ("-1 -9223372036854775808 bitshift 0 eq", "right shift by i64::MIN zeroes"),
        ("1 9223372036854775807 bitshift 0 eq", "left shift by i64::MAX zeroes"),
    ];
    for (expr, label) in cases {
        let r = read(&format!("{expr} {{ 0 0 10 10 rectfill }} if"));
        assert_eq!(objects(&r.document).len(), 1, "{label}: {expr} ({:?})", r.warnings);
    }
}

/// The stops (offset, grey's black ink or red) and the start and end of the linear gradient `n` is
/// filled with.
fn linear_stops(n: &Node) -> (Vec<(f32, f32)>, Point, Point) {
    let Some(Paint::Gradient(g)) = fill(n) else { panic!("not a gradient: {:?}", fill(n)) };
    assert_eq!(g.gradient.kind, GradientKind::Linear);
    let level = |c: &Color| match *c {
        Color::Gray { k } => k,
        Color::Rgb { r, .. } => r,
        other => panic!("{other:?}"),
    };
    let geom = g.geom.unwrap();
    (g.gradient.stops.iter().map(|s| (s.offset, level(&s.color))).collect(), geom.start, geom.end)
}

/// A diagonal gradient written in a unit square and stretched to its box, for `shfill` and as a
/// pattern: each point has the color the file gives it.
#[test]
fn a_linear_gradient_in_an_uneven_space_keeps_its_lines_of_one_color() {
    let axial = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 1 1] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>";
    for body in [
        format!("10 40 translate 80 20 scale 0 0 1 1 rectclip {axial} shfill"),
        format!("<< /PatternType 2 /Shading {axial} >> [80 0 0 20 10 40] makepattern setpattern 10 40 80 20 rectfill"),
    ] {
        let o = objects(&read(&body).document);
        let Some(Paint::Gradient(g)) = fill(&o[0]) else { panic!("{:?}", o[0]) };
        let geom = g.geom.unwrap();
        for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0), (0.2, 0.7)] {
            let at = geom.param_at(GradientKind::Linear, Point::new(10.0 + 80.0 * x, 60.0 - 20.0 * y));
            assert!((at - (x + y) / 2.0).abs() < 1e-6, "{body}: {at} at {x}, {y} of the square");
        }
    }
}

#[test]
fn abutting_strips_of_a_gradient_become_one_gradient() {
    // A grey ramp drawn right to left as 40 strips 2 pt wide under a clip, after a strip of no
    // width on its right edge: the clip path filled with one linear gradient, without seams.
    let r = read(
        "gsave 10 10 80 80 rectclip 90 10 0 80 rectfill
         0 1 39 { /i exch def i 39 div setgray 88 i 2 mul sub 10 2 80 rectfill } for grestore",
    );
    let o = objects(&r.document);
    assert_eq!(o.len(), 1, "{o:#?}");
    let n = &o[0];
    assert!(matches!(n.kind, NodeKind::Path { .. }));
    assert!(near(bounds(n), Rect::new(10.0, 10.0, 90.0, 90.0)), "{:?}", bounds(n));
    let (stops, start, end) = linear_stops(n);
    // A straight ramp needs only its two ends, at the middles of the end strips: black on the
    // right, white on the left.
    assert_eq!(stops.len(), 2, "{stops:?}");
    let x = |t: f32| start.x + (end.x - start.x) * f64::from(t);
    assert!((start.y - end.y).abs() < 1e-6);
    let ((t0, k0), (t1, k1)) = (stops[0], stops[1]);
    // A grey's level is its black ink: 1 for black.
    let (dark, light) = if k0 > k1 { ((x(t0), k0), (x(t1), k1)) } else { ((x(t1), k1), (x(t0), k0)) };
    assert!((dark.0 - 89.0).abs() < 0.01 && (dark.1 - 1.0).abs() < 1e-6, "{dark:?}");
    assert!((light.0 - 11.0).abs() < 0.01 && light.1.abs() < 1e-6, "{light:?}");
}

#[test]
fn strips_under_a_larger_clip_keep_the_clip() {
    // The same ramp under a clip larger than the strips: the gradient fills only where the
    // strips were, still clipped, not the whole clip.
    let r = read(
        "gsave 5 5 90 90 rectclip
         0 1 39 { /i exch def i 39 div setgray 88 i 2 mul sub 10 2 80 rectfill } for grestore",
    );
    let o = objects(&r.document);
    assert_eq!(o.len(), 1, "{o:#?}");
    let NodeKind::Group { children, clip: true } = &o[0].kind else { panic!("not a clipping group: {:#?}", o[0]) };
    let [_, fill] = children.as_slice() else { panic!("{children:#?}") };
    assert!(near(bounds(fill), Rect::new(10.0, 10.0, 90.0, 90.0)), "{:?}", bounds(fill));
    let (stops, _, _) = linear_stops(fill);
    assert_eq!(stops.len(), 2, "{stops:?}");
}

#[test]
fn turned_strips_become_a_gradient_across_them() {
    // Strips drawn in a turned space: the gradient runs square to them.
    let r = read("50 50 translate 30 rotate 0 1 19 { /i exch def i 19 div 0 0 setrgbcolor i 2 mul 20 sub -20 2 40 rectfill } for");
    let o = objects(&r.document);
    assert_eq!(o.len(), 1, "{o:#?}");
    let (stops, start, end) = linear_stops(&o[0]);
    assert_eq!(stops.len(), 2, "{stops:?}");
    let d = end - start;
    // 30° in PostScript's y-up space is −30° in the document's y-down one.
    let angle = d.y.atan2(d.x).to_degrees();
    assert!((angle + 30.0).abs() < 0.01 || (angle - 150.0).abs() < 0.01, "{angle}");
    assert!((d.hypot() - 40.0).abs() < 0.01, "{}", d.hypot());
}

#[test]
fn abutting_blocks_of_distinct_colours_stay_apart() {
    // Side by side but each a different colour (a row of swatches): not a gradient.
    let blocks: String =
        (0..8).map(|i| format!("{} {} {} setrgbcolor {} 10 10 80 rectfill ", i % 2, (i / 2) % 2, (i / 4) % 2, 10 + i * 10)).collect();
    assert_eq!(objects(&read(&blocks).document).len(), 8);
    // Too few strips to be sure of.
    let few: String = (0..5).map(|i| format!("{} setgray {} 10 2 80 rectfill ", f64::from(i) / 40.0, 10 + i * 2)).collect();
    assert_eq!(objects(&read(&few).document).len(), 5);
    // Strips with gaps between them.
    let gaps: String = (0..10).map(|i| format!("{} setgray {} 10 2 80 rectfill ", f64::from(i) / 40.0, 10 + i * 3)).collect();
    assert_eq!(objects(&read(&gaps).document).len(), 10);
}

/// A string a program scans again and again (`token`) makes a fresh copy each time, and the copies
/// count against the memory budget.
#[test]
fn rescanned_strings_are_charged() {
    let body = "/s 1048576 string def s 0 40 put s 1048575 41 put\n1100 { s token pop pop pop } repeat\n";
    let e = import(&eps(body)).unwrap_err();
    assert!(e.contains("too much memory"), "{e}");
    // A few scans stay far within it.
    let r = import(&eps("/s 1048576 string def s 0 40 put s 1048575 41 put\n20 { s token pop pop pop } repeat\n")).unwrap();
    assert!(!r.warnings.iter().any(|w| w.contains("too much memory")), "{:?}", r.warnings);
}

/// An image names no more data sources than a color space has components: thousands of references
/// to one string are refused before any is copied.
#[test]
fn an_image_with_thousands_of_data_sources_is_refused() {
    let sources = "<80> ".repeat(2048);
    let e = import(&eps(&format!(
        "/DeviceCMYK setcolorspace << /ImageType 1 /Width 1 /Height 1 /BitsPerComponent 8 \
         /MultipleDataSources true /ImageMatrix [1 0 0 1 0 0] /DataSource [{sources}] >> image"
    )))
    .unwrap_err();
    assert!(e.contains("rangecheck") && e.contains("DataSource"), "{e}");
}

/// A filter over the program's own file that fails to decode is spent: a program that catches the
/// error and reads again gets the end of the file, not the same decode over again.
#[test]
fn a_failed_filter_decode_is_not_tried_again() {
    let body = "/f currentfile /FlateDecode filter def\n/n 0 def 3 { { f read { pop } if } stopped { /n n 1 add def } if } repeat\n\
                n 1 eq { 0 0 10 10 rectfill } if\n";
    let r = import(&eps(body)).unwrap();
    let mut paths = 0;
    r.document.walk(|n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
    assert_eq!(paths, 1, "{:?}", r.warnings);
}
