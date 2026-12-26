//! Color spaces: what selecting one costs against the operation and memory budgets, however long
//! the strings, names and arrays that describe it are.

use std::rc::Rc;

use vectorcraft_color::{Color, Paint};

use super::obj::{Op, PsError, VALUES_COPIED};
use super::tests::{fill, objects, read};
use super::tests_strings::after;

/// Bytes, or values, in the long operands.
const LONG: usize = 1 << 20;
/// The operations counted for [`LONG`] bytes or values.
const LONG_OPS: u64 = (LONG / 256) as u64;
/// Bytes in the name of a swatch that a [`LONG`] name is shortened to.
const SHORT: usize = 1024;
/// The operations counted for [`SHORT`] bytes.
const SHORT_OPS: u64 = (SHORT / 256) as u64;

/// The bytes the two lists of the spot inks used take for a new ink with a name of `name` bytes.
const fn listed(name: usize) -> usize {
    2 * name + size_of::<(String, Color)>() + size_of::<(Rc<str>, Color)>()
}

/// Runs `setcolorspace` on the operand `src` leaves: the error raised, if any, and the operations
/// and the bytes it counted.
fn select(src: &str) -> (Option<&'static str>, u64, usize) {
    let mut it = after(src.as_bytes());
    let (ops, bytes) = (it.ops_left(), it.allocated());
    let error = match it.op(Op::SetColorSpace) {
        Ok(()) => None,
        Err(PsError::Ps(name, _)) => Some(name),
        Err(e) => panic!("{src}: {e:?}"),
    };
    let cost = (error, ops - it.ops_left(), it.allocated() - bytes);
    it.release();
    cost
}

/// Everything read of a color space counts: the lookup string of an indexed space, wherever the
/// space is, a family or an ink given as a string or as a long name, and the entries of an array of
/// inks.
#[test]
fn selecting_a_color_space_counts_what_it_reads() {
    // A string's text takes up to three times its bytes.
    let text = 3 * LONG;
    for (space, expected) in [
        ("[/Indexed /DeviceGray 0 s]", (None, LONG_OPS, LONG)),
        ("[/Pattern [/Indexed /DeviceGray 0 s]]", (None, LONG_OPS, LONG)),
        ("[s]", (Some("undefined"), LONG_OPS, text)),
        ("[n]", (Some("undefined"), LONG_OPS, 0)),
        ("n", (Some("undefined"), LONG_OPS, 0)),
        // An ink's long name is shortened, which takes a copy. The paint names a single ink's swatch:
        // a second copy of the short name, and the lists of the spot inks used keep it.
        ("[/Separation s /DeviceGray {}]", (None, LONG_OPS + SHORT_OPS, text + SHORT + listed(SHORT))),
        ("[/Separation n /DeviceGray {}]", (None, LONG_OPS + SHORT_OPS, SHORT + listed(SHORT))),
        ("[/DeviceN [s n] /DeviceGray {}]", (None, 2 * LONG_OPS, text + 2 * SHORT)),
        ("[/DeviceN 1048576 array /DeviceGray {}]", (None, LONG_OPS, 0)),
        // 33 inks are one too many: none of their names is read.
        ("[/DeviceN [33 { s } repeat] /DeviceGray {}]", (Some("limitcheck"), 0, 0)),
    ] {
        assert_eq!(select(&format!("/s {LONG} string def /n s cvn def {space}")), expected, "{space}");
    }
}

/// A lookup procedure counts one operation for each entry it is run for, an empty one too, and
/// the table it makes counts as memory.
#[test]
fn a_lookup_procedure_counts_its_table() {
    assert_eq!(select("[/Indexed /DeviceGray 4095 {}]"), (None, 4096, 4096 * 8));
}

/// The spaces files use cost next to nothing.
#[test]
fn short_color_spaces_count_little() {
    for (space, bytes) in [
        ("/DeviceRGB", 0),
        ("[/DeviceCMYK]", 0),
        ("[/Indexed /DeviceRGB 1 <ff000000ff00>]", 6),
        ("[/Separation (Gold) /DeviceGray {}]", 12 + listed(4)),
    ] {
        assert_eq!(select(space), (None, 0, bytes), "{space}");
    }
}

/// Of a color space's array only the family and its three operands are copied.
#[test]
fn a_long_color_space_array_is_not_copied() {
    let src = format!("{LONG} array dup 0 /DeviceGray put");
    let mut it = after(src.as_bytes());
    VALUES_COPIED.with(|n| n.set(0));
    assert_eq!(it.op(Op::SetColorSpace), Ok(()));
    assert_eq!(VALUES_COPIED.with(std::cell::Cell::get), 4);
    it.release();
}

/// A program that selects a space with a long lookup string over and over stops at the memory
/// budget; what it drew before stays.
#[test]
fn a_long_lookup_string_selected_in_a_loop_runs_out_of_memory() {
    let r = read(
        "/cs [/Indexed /DeviceGray 0 4194304 string] def 0 0 10 10 rectfill \
         300 { cs setcolorspace } repeat 20 20 10 10 rectfill",
    );
    assert_eq!(objects(&r.document).len(), 1, "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("the program uses too much memory")), "{:?}", r.warnings);
}

/// Lookup strings and lookup procedures give the same colors.
#[test]
fn indexed_colors_come_from_a_string_or_a_procedure() {
    for lookup in ["<ff000000ff00>", "{ 0 eq { 1 0 0 } { 0 1 0 } ifelse }"] {
        let r = read(&format!("[/Indexed /DeviceRGB 1 {lookup}] setcolorspace 0 0 9 9 rectfill 1 setcolor 0 0 9 9 rectfill"));
        let fills: Vec<Paint> = objects(&r.document).iter().map(|n| fill(n).unwrap().clone()).collect();
        assert_eq!(fills, [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 1.0, 0.0)].map(Paint::solid), "{lookup}");
    }
}

/// Over a Separation or DeviceN base the table holds tints (PLRM 3rd ed., §4.8.4): one ink links to
/// its spot swatch, several take the color of the tint transform.
#[test]
fn indexed_colors_over_inks_go_through_the_tint_transform() {
    let gold = "[/Separation (Gold) /DeviceCMYK { dup 0 exch 0.5 mul 0 }]";
    for lookup in ["<00ff>", "{}"] {
        let r = read(&format!("[/Indexed {gold} 1 {lookup}] setcolorspace 1 setcolor 0 0 9 9 rectfill"));
        let full = Color::cmyk(1.0, 0.0, 0.5, 0.0);
        let want = Paint::Solid { color: full, swatch: Some("Gold".into()), tint: 1.0 };
        assert_eq!(fill(&objects(&r.document)[0]), Some(&want), "{lookup}");
        let swatch = r.document.swatch("Gold").unwrap();
        assert!(swatch.spot && swatch.paint.color() == Some(full), "{lookup}: {swatch:?}");
    }
    let r = read(
        "[/Indexed [/DeviceN [/Cyan /Black] /DeviceCMYK { 0 0 3 -1 roll }] 1 <ff0000ff>] setcolorspace \
         0 0 9 9 rectfill 1 setcolor 0 0 9 9 rectfill",
    );
    let fills: Vec<Paint> = objects(&r.document).iter().map(|n| fill(n).unwrap().clone()).collect();
    assert_eq!(fills, [Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0)].map(Paint::solid));
}

/// A tint transform that leaves too few values is the same error in an indexed space as in the inks'
/// own.
#[test]
fn a_broken_tint_transform_is_an_error_under_an_indexed_space_too() {
    let inks = "[/Separation (Gold) /DeviceCMYK { pop }]";
    for space in [inks.to_string(), format!("[/Indexed {inks} 0 <ff>]")] {
        assert_eq!(select(&space).0, Some("stackunderflow"), "{space}");
    }
}

/// An index past the end of the table is a `rangecheck`, one too large to multiply included.
#[test]
fn an_index_past_the_table_is_refused() {
    for index in ["2", "1e300"] {
        let src = format!("[/Indexed /DeviceRGB 1 <ff000000ff00>] setcolorspace {index}");
        let mut it = after(src.as_bytes());
        let r = it.op(Op::SetColor);
        assert!(matches!(r, Err(PsError::Ps("rangecheck", _))), "{index}: {r:?}");
        it.release();
    }
}
