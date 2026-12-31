//! A procedure that runs itself, through whichever operator, stops at the nesting limit with an
//! error, whatever stack the import has.

use vectorcraft_doc::NodeKind;

use super::interp::{MAX_NESTED_OPS, STACK_ROOM};
use super::tests::{all, eps};
use super::{Affine, Dsc, Program, Rect, import, run_within, tests_cid};

/// The operator that runs the procedure, and a program whose `f` runs itself through it.
const THROUGH: &[(&str, &str)] = &[
    ("a name", "/f { f } def f"),
    ("exec", "/f { /f load exec } def f"),
    ("if", "/f { true { f } if } def f"),
    ("ifelse", "/f { true { f } { } ifelse } def f"),
    ("for", "/f { 0 1 1 { pop f } for } def f"),
    ("for with reals", "/f { 0 0.5 1 { pop f } for } def f"),
    ("repeat", "/f { 2 { f } repeat } def f"),
    ("loop", "/f { { f } loop } def f"),
    ("stopped", "/f { { f } stopped } def f"),
    ("forall over an array", "/f { [1 2] { pop f } forall } def f"),
    ("forall over a string", "/f { (ab) { pop f } forall } def f"),
    ("forall over a dictionary", "/f { << /a 1 >> { pop pop f } forall } def f"),
    ("resourceforall", "/K 1 /Thing defineresource pop /f { (*) { pop f } 9 string /Thing resourceforall } def f"),
    ("an executable string", "/f { (f) cvx exec } def f"),
    ("an executable file", "/f { (f ) 0 () /SubFileDecode filter cvx exec } def f"),
    ("pathforall", "/f { 0 0 moveto { pop pop f } { } { } { } pathforall } def f"),
    ("kshow", "/Helvetica findfont 9 scalefont setfont 9 9 moveto /f { { pop pop f } (ab) kshow } def f"),
    ("cshow", "/Helvetica findfont 9 scalefont setfont 9 9 moveto /f { { pop pop pop f } (ab) cshow } def f"),
    ("image", "/f { 1 1 8 [1 0 0 1 0 0] { f (a) } image } def f"),
    ("imagemask", "/f { 1 1 true [1 0 0 1 0 0] { f (a) } imagemask } def f"),
    ("colorimage", "/f { 1 1 8 [1 0 0 1 0 0] { f (abc) } false 3 colorimage } def f"),
    ("the data of an image left out", "/f { 10000 10000 8 [1 0 0 1 0 0] { f (a) } false 3 colorimage } def f"),
    ("a filter's source", "/f { { f (a) } /ASCIIHexDecode filter 9 string readstring } def f"),
    ("a tint transform", "/f { [/Separation /Ink /DeviceGray { f }] setcolorspace 1 setcolor } def f"),
    ("a tint transform of two inks", "/f { [/DeviceN [/A /B] /DeviceGray { f }] setcolorspace 1 1 setcolor } def f"),
    ("the table of indexed colors", "/f { [/Indexed /DeviceGray 1 { f 0 }] setcolorspace } def f"),
    ("execform", "/f { << /FormType 1 /BBox [0 0 9 9] /Matrix [1 0 0 1 0 0] /PaintProc { pop f } >> execform } def f"),
    ("a user path", "/f { { f } uappend } def f"),
    ("ufill", "/f { { f } ufill } def f"),
    ("ustroke", "/f { { f } ustroke } def f"),
];

/// [`THROUGH`] in type of a composite font: `/TestFont` is in the file, `/X` is only named in it.
const THROUGH_COMPOSITE_TYPE: [(&str, &str); 4] = [
    ("kshow over a CMap", "/TestFont 9 selectfont 9 9 moveto /f { { pop pop f } (AB) kshow } def f"),
    ("cshow over a CMap", "/TestFont 9 selectfont 9 9 moveto /f { { pop pop pop /TestFont 9 selectfont f } (AB) cshow } def f"),
    (
        "kshow in a font only named",
        "/X /Identity-H [/NotInFile] composefont 9 scalefont setfont 9 9 moveto /f { { pop pop f } <00410042> kshow } def f",
    ),
    (
        "cshow in a font only named",
        "/X /Identity-H [/NotInFile] composefont 9 scalefont setfont 9 9 moveto \
         /f { { pop pop pop /X 9 selectfont f } <00410042> cshow } def f",
    ),
];

/// What stops each of the files of [`THROUGH`] and [`THROUGH_COMPOSITE_TYPE`], as `stop` gives it,
/// is the nesting limit.
fn all_stop_at_the_limit(stop: impl Fn(&[u8]) -> Option<String> + Sync) {
    let composite = THROUGH_COMPOSITE_TYPE.iter().map(|(what, program)| (what, tests_cid::program(true, program)));
    for (what, file) in THROUGH.iter().map(|(what, program)| (what, eps(program))).chain(composite) {
        let why = vectorcraft_testkit::with_stack(1 << 20, || stop(&file));
        assert_eq!(why.as_deref(), Some("procedures nest too deeply"), "through {what}");
    }
}

#[test]
fn procedures_nested_through_any_operator_stop_at_the_limit() {
    all_stop_at_the_limit(|file| {
        // An error, or a warning where the first characters of the type were drawn.
        let why = import(file).map_or_else(|e| e, |read| read.warnings.join("\n"));
        Some(why.split_once('(')?.1.split_once(')')?.0.to_string())
    });
}

/// Where the program has only the caller's stack, as on the web.
#[test]
fn procedures_nested_through_any_operator_stop_on_the_callers_stack() {
    all_stop_at_the_limit(|file| {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        run_within(Program::Held(file), &Dsc::read(file), Affine::IDENTITY, page, STACK_ROOM).result.err()
    });
}

/// On the caller's stack, 24 operators that run procedures nest inside one another and 25 don't,
/// while procedures that run themselves through `if` go on to the limit every one has.
#[test]
fn control_operators_nest_deeper_on_the_callers_stack() {
    let stop_in = |room: usize, left: u32, through: &str| {
        let file = eps(&format!("/left {left} def /f {{ left 0 gt {{ /left left 1 sub def {through} }} if }} def f 0 0 5 5 rectfill"));
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        run_within(Program::Held(&file), &Dsc::read(&file), Affine::IDENTITY, page, room).result.err()
    };
    let stop = |left, through| stop_in(STACK_ROOM, left, through);
    let outline = "newpath 0 0 moveto { pop pop f } { } { } { } pathforall";
    assert_eq!(stop(MAX_NESTED_OPS, outline), None);
    assert_eq!(stop(MAX_NESTED_OPS + 1, outline).as_deref(), Some("procedures nest too deeply"));
    assert_eq!(stop(100, "f"), None);
    // The same procedures stop where they have less stack to take.
    assert_eq!(stop_in(32 << 10, 100, "f").as_deref(), Some("procedures nest too deeply"));
}

/// A program within the limit reads whole from a thread with a small stack: 70 `kshow`s inside one
/// another, 350 levels (`f`, `if`, `kshow` and their procedures).
#[test]
fn deep_nesting_within_the_limit_reads_whole_on_a_small_stack() {
    let file = eps("/Helvetica findfont 9 scalefont setfont 9 9 moveto /left 70 def \
         /f { left 0 gt { /left left 1 sub def { pop pop f } (ab) kshow } if } def f \
         left 0 eq { 0 0 5 5 rectfill } if");
    let read = vectorcraft_testkit::with_stack(1 << 20, || import(&file)).unwrap();
    assert!(!read.warnings.iter().any(|w| w.contains("read up to an error")), "{:?}", read.warnings);
    let paths = all(&read.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).count();
    assert_eq!(paths, 1, "the square after the type");
}
