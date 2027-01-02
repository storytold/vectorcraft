//! What the objects a program holds and the filters it runs count for: the memory of strings,
//! arrays, dictionaries and graphics states for as long as they live, and the work of a filter
//! also when it fails.

use std::rc::Rc;

use craft_geom::{Affine, PathData, Rect};
use vectorcraft_doc::source::{Chunks, with_art_chunk, with_free};
use vectorcraft_doc::{Appearance, Document, Node, NodeId};

use super::graphics::{FAR_AWAY, GState, NO_MEMORY_FOR_ART, Out, SavedSize, TOO_MUCH};
use super::interp::{Interp, NO_MEMORY, max_ops, with_live_limit, with_ops_limit};
use super::obj::{Obj, Op, PsError, Res, live_bytes};
use super::text::KernAppearances;

/// An interpreter that ran `src`, and how that ended.
fn ran(src: &str) -> (Interp<'_>, Res) {
    let mut doc = Document::new(100.0, 100.0);
    doc.layers.clear();
    let page = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
    let mut it = Interp::new(src.as_bytes(), GState::default(), Out::new(doc, page, Rect::new(0.0, 0.0, 100.0, 100.0)));
    let end = it.run();
    (it, end)
}

/// The operations `src` spent, when it left `failed` on the stack (`stopped`'s result).
fn spent(src: &str, failed: bool) -> u64 {
    let (it, end) = ran(src);
    assert_eq!(end, Ok(()), "{:.200}", src);
    assert!(matches!(it.stack.last(), Some(Obj::Bool(b)) if *b == failed), "{:.200}", src);
    max_ops() + 64 * src.len() as u64 - it.ops_left()
}

/// The circles that bound a round gradient count against the operation budget whole, as a clip does:
/// also the pieces of a large one that lie far from the page.
#[test]
fn the_circles_of_a_round_gradient_count_whole() {
    for paint in ["shfill", "/sh exch def << /PatternType 2 /Shading sh >> matrix makepattern setpattern 0 0 100 100 rectfill"] {
        let ops = |extend: &str| {
            let function = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>";
            let circles = "/Coords [-100000000000 50 100000000020 -100000000000 50 100000000050]";
            spent(&format!("<< /ShadingType 3 /ColorSpace /DeviceGray {circles} /Extend [{extend}] /Function {function} >> {paint} false"), false)
        };
        // Extended at both ends, nothing bounds it. Each of the circles has 102 pieces, a few of
        // them near the page.
        let (whole, ring) = (ops("true true"), ops("false false"));
        assert!(ring >= whole + 200, "{paint}: {whole}, {ring}");
    }
}

/// The outline of a fill under transfer functions is measured a piece at a time, up to the first one that paints. Each
/// piece counts as an operation, so a fill with more of them than the program has operations left ends the program.
#[test]
fn a_fill_under_transfer_functions_is_measured_a_piece_at_a_time() {
    // Each of these curves is about 2,000 straight lines at the precision that its bounds are measured with.
    let ops = |paint: &str| {
        let curve = "-1000000 0 moveto -1000000 1000000 1000000 1000000 1000000 0 curveto closepath";
        spent(&format!("{{0 add}} settransfer 100 {{ {curve} }} repeat {paint} false"), false)
    };
    let (built, filled) = (ops("newpath"), ops("fill"));
    assert!(filled < built + 1_000, "{built}, {filled}");

    // Each of these outlines has five pieces. It goes around the corner of the clip and paints nothing inside.
    let around = |paint: &str| {
        let outline = "0 60 moveto 0 7 7 0 60 0 curveto 60 60 lineto closepath";
        format!("{{0 add}} settransfer 0 0 10 10 rectclip 5000 {{ {outline} }} repeat {paint}")
    };
    let src = around("newpath");
    let (it, end) = ran(&src);
    assert_eq!(end, Ok(()));
    // Enough to read the 20,000 elements of the path, but not for the 25,000 pieces too.
    let limit = it.used().1 + 30_000;
    let src = around("fill");
    let (it, end) = with_ops_limit(limit - 64 * src.len() as u64, || ran(&src));
    assert_eq!(end, Err(PsError::Limit("the program runs too long")));
    assert_eq!(it.used().1, limit + 1, "the measure stops at the first operation past the limit");
}

/// Type drawn before the budget ends in the middle of its string stays in the document, so it warns
/// that its characters may differ from the file's: characters placed one by one (`yshow`), and text
/// objects too far apart for tracking (`xshow`).
#[test]
fn type_drawn_before_a_show_runs_out_of_budget_warns_of_its_cmap() {
    for show in ["[0 30] yshow", "[300 0] xshow"] {
        // The loop costs more than the budget that the program's length adds.
        let src = format!("10000 {{0 pop}} repeat /X /78-RKSJ-H [/Ryumin-Light] composefont 20 scalefont setfont 10 20 moveto <93fa93fa> {show}");
        let budget = 64 * src.len() as u64;
        let (it, end) = ran(&src);
        assert_eq!(end, Ok(()), "{show}");
        let used = max_ops() + budget - it.ops_left();
        let mut cut_short = 0;
        // Setting one of the characters costs 492 operations.
        for short in (0..1000).step_by(100) {
            let (it, end) = with_ops_limit(used - budget - short, || ran(&src));
            if it.out.drawn.is_empty() {
                continue;
            }
            assert!(it.out.warnings.iter().any(|w| w == super::text::NEAR_CMAP), "{show}, {short} short: {:?}", it.out.warnings);
            cut_short += usize::from(end.is_err() && it.out.drawn.len() == 1);
        }
        assert!(cut_short > 0, "{show}: no budget ends between the two characters");
    }
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

/// Data that fails after a filter made about a megabyte of it is charged for that megabyte, from a
/// string, a file and the program's own data. A program catches the error with `stopped`, so an
/// uncharged failure could run again for each operation of the budget.
#[test]
fn a_filter_that_fails_is_charged_for_what_it_made() {
    const MADE: usize = 1 << 20;
    let mut flate = crate::ps::deflate(&vec![0u8; MADE]);
    *flate.last_mut().unwrap() ^= 0xFF; // the checksum
    let mut lzw = craft_stream_codecs::lzw::encode(&vec![0u8; MADE], true);
    let end = lzw.len() - 8;
    lzw[end..].fill(0xFF); // codes past the table
    let mut runs = [129u8, 200].repeat(MADE / 128);
    runs.extend([5, 0]); // six bytes announced, one there
    for (filter, data) in [("FlateDecode", flate), ("LZWDecode", lzw), ("RunLengthDecode", runs)] {
        let data = hex(&data);
        for program in [
            format!("{{ <{data}> /{filter} filter }} stopped"),
            format!("{{ <{data}> /ReusableStreamDecode filter /{filter} filter }} stopped"),
            format!("{{ currentfile /ASCIIHexDecode filter /{filter} filter 1 string readstring }} stopped\n{data}>"),
        ] {
            let spent = spent(&program, true);
            assert!(spent > MADE as u64 / 128, "{filter}: {spent} operations, {:.60}", program);
        }
    }
}

/// A row of fax data can take one bit and make one byte, and the end of two-dimensional data is
/// searched for bit by bit: both are charged.
#[test]
fn fax_rows_and_the_search_for_their_end_are_charged() {
    // Each 1 bit codes a white row like the one above it.
    let rows = format!("{{ <{}> << /K -1 /Columns 1 /Rows 32768 /EndOfBlock false >> /CCITTFaxDecode filter }} stopped", "ff".repeat(4096));
    let count = spent(&rows, false);
    assert!(count > 32_000, "{count} operations");
    // No end of line in 64 KiB of zeros, and no row either.
    let zeros = format!("{{ <{}> << /K 1 /Columns 70 >> /CCITTFaxDecode filter }} stopped", "00".repeat(1 << 16));
    let count = spent(&zeros, true);
    assert!(count > 8000, "{count} operations");
}

/// Paints in a gradient of 2,050 stops (about 160 KB), the most a stitched shading gives.
pub(super) const GRADIENT: &str = "/F << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> def \
    /S << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function << /FunctionType 3 /Domain [0 1] \
    /Functions [ 1025 { F } repeat ] /Bounds [ 1 1 1024 { 1025 div } for ] >> >> def \
    << /PatternType 2 /Shading S >> matrix makepattern setpattern";

/// What a program holds counts for its memory however it was made: entries added to a dictionary,
/// arrays and dictionaries built from operands, the objects themselves when they are empty, the
/// names in a text that runs again and again, and the gradient a graphics state object or a saved
/// graphics state paints in.
#[test]
fn what_a_program_holds_is_limited() {
    let keep = |n: usize, made: &str| format!("/k {n} array def 0 1 {} {{ k exch {made} put }} for", n - 1);
    // A text of 60,000 `A`s after a `/`, and as the one name in a procedure.
    let name = "/s 60001 string def 0 1 60000 { s exch 65 put } for s 0 47 put";
    let procedure = "/s 60002 string def 0 1 60001 { s exch 65 put } for s 0 123 put s 60001 125 put";
    // A procedure of 30,000 names of one letter, which take more than their text.
    let short = "/s 60002 string def 1 2 59999 { s exch (/a) putinterval } for s 0 123 put s 60001 125 put";
    for program in [
        format!("{name} {}", keep(100, "s 1 60000 getinterval token pop exch pop")),
        format!("{short} {}", keep(3, "s cvx exec")),
        format!("{name} {}", keep(100, "s cvx exec")),
        format!("{name} {}", keep(100, "s token pop exch pop")),
        format!("{procedure} {}", keep(100, "s cvx exec")),
        "/d 1 dict def 0 1 200000 { d exch 0 put } for".to_string(),
        "0 1 200000 { dup def } for".to_string(),
        keep(4000, "[ 0 1 100 { } for ]"),
        keep(4000, "0 1 100 { } for 101 packedarray"),
        keep(2000, "<< 0 1 199 { dup } for >>"),
        format!("/a 1 dict def 0 1 199 {{ a exch 0 put }} for {}", keep(2000, "a 1 dict copy")),
        keep(100_000, "1 dict"),
        keep(100_000, "0 string"),
        keep(100_000, "gstate"),
        format!("{GRADIENT} {}", keep(100, "gstate")),
        format!("{GRADIENT} 100 {{ gsave }} repeat"),
    ] {
        let (mut it, end) = with_live_limit(4 << 20, || ran(&program));
        assert_eq!(end, Err(PsError::Limit("the program uses too much memory")), "{program}");
        it.release();
    }
}

/// The room for the states that `kshow` keeps for its letters counts for as long as it is there, also
/// once the letters are placed and their states are gone.
#[test]
fn the_room_for_the_states_of_kshow_letters_counts_until_it_is_free() {
    let (mut it, end) = ran("0 setgray");
    assert_eq!(end, Ok(()));
    let before = live_bytes();
    let mut kept = KernAppearances::new();
    for _ in 0..100 {
        assert_eq!(kept.capture(&mut it), Ok(()));
    }
    assert_eq!(kept.take_all(), 100);
    // A state holds more than its matrix of 48 bytes.
    let held = live_bytes() - before;
    assert!(held > 100 * std::mem::size_of::<Affine>(), "{held}");
    drop(kept);
    assert_eq!(live_bytes(), before);
    it.release();
}

/// Each object drawn in a gradient, and each run of its type, holds a copy of the gradient, which
/// counts for the program's 1 GiB of memory, as an image mask's or a gradient's copies of the name
/// of its ink do, once each. Type added to the path, an image mask that paints nothing, an object
/// left out because it is far off the page, and a gradient that is replaced or can't be made leave
/// no copy.
#[test]
fn the_paints_of_the_art_drawn_are_counted() {
    // Is less than 2 MB of the memory left?
    let nearly_all = |paint: &str, drawing: &str| {
        let src = format!("{paint} /Helvetica findfont 10 scalefont setfont 0 0 moveto {drawing}");
        let (mut it, end) = ran(&src);
        assert_eq!(end, Ok(()), "{drawing}");
        let full = it.alloc((1 << 30) - 2_000_000).is_err();
        it.release();
        full
    };
    let characters = "ab".repeat(20);
    let tracked = format!("({characters}) [{}] xshow", "10 20 ".repeat(20));
    let changed = format!("0 setgray {{ pop pop 0 1 rmoveto S2 setpattern }} ({characters}) kshow");
    let gradient = format!("{GRADIENT} /S2 << /PatternType 2 /Shading S >> matrix makepattern def");
    let outlines = "/Ryumin-Light-90ms-RKSJ-H findfont 20 scalefont setfont 20 { <4142> false charpath newpath 0 0 moveto } repeat".to_string();
    for drawing in ["", &outlines, "20 { 1 1 true [1 0 0 1 0 0] { <00> } imagemask } repeat"] {
        assert!(!nearly_all(&gradient, drawing), "{drawing}");
    }
    for drawing in [
        "20 { 0 0 9 9 rectfill } repeat",
        "20 { 0 0 9 9 rectstroke } repeat",
        "20 { (A) show } repeat",
        "20 { 1 1 true [1 0 0 1 0 0] { <80> } imagemask } repeat",
        "20 { 2 1 true [1 0 0 1 0 0] { <80> } imagemask } repeat",
        "10 { 0 0 moveto (ab) [1 1] yshow } repeat",
        &tracked,
        &changed,
    ] {
        assert!(nearly_all(&gradient, drawing), "{drawing}");
        // The same two million points above the page, where all of it is left out.
        let far = format!("0 2000000 translate 0 0 moveto {drawing}");
        assert!(!nearly_all(&gradient, &far), "{far}");
    }
    assert!(nearly_all(&gradient, "20 { S shfill } repeat"));
    // An ink with a name of `name` characters, up to the 1,024 that aren't shortened.
    let ink = |name: usize| format!("/I [/Separation {name} string cvn /DeviceGray {{ 1 exch sub }}] def I setcolorspace 1 setcolor");
    let linear = "<< /ShadingType 2 /ColorSpace I /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>";
    let patterns = format!("20 {{ << /PatternType 2 /Shading {linear} >> matrix makepattern setpattern }} repeat");
    let shfills = |n: usize| format!("{n} {{ {linear} shfill }} repeat");
    let masks = "40 { 1 1 true [1 0 0 1 0 0] { <80> } imagemask } repeat";
    let far = format!("0 2000000 translate {masks}");
    // The second half of its function is no function, which is found after stops of the first half.
    let broken = "20 { { << /ShadingType 2 /ColorSpace I /Coords [0 0 100 0] /Function << /FunctionType 3 /Domain [0 1] /Bounds [0.5] \
        /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> 0] >> >> shfill } stopped \
        not { broken } if } repeat";
    // How many copies of the ink's name `drawing` leaves: what it takes more when the name is 1,000
    // characters longer, besides the ink itself.
    let named = |drawing: &str| {
        let used = |name: usize| {
            let src = format!("{} 0 0 moveto {drawing}", ink(name));
            let (mut it, end) = ran(&src);
            assert_eq!(end, Ok(()), "{drawing}");
            let used = it.used().0;
            it.release();
            used
        };
        used(1024) - used(24)
    };
    let of_ink = named("");
    // A gradient of two stops has two copies of the name.
    for (drawing, copies) in [(&*patterns, 0), (&*far, 0), (broken, 0), (masks, 40), (&*shfills(9), 18), (&*shfills(20), 40)] {
        assert_eq!(named(drawing) - of_ink, copies * 1000, "{drawing}");
    }
    // The gradient painted in counts for its two copies of the name until another paint replaces it.
    let held = |then: &str| {
        let before = live_bytes();
        let src = format!("{} << /PatternType 2 /Shading {linear} >> matrix makepattern setpattern {then}", ink(1024));
        let (mut it, end) = ran(&src);
        assert_eq!(end, Ok(()), "{then}");
        let held = live_bytes() - before;
        it.release();
        held
    };
    let (gradient, gray) = (held(""), held("0 setgray"));
    assert!(gradient >= gray + 2 * 1024, "{gradient} and {gray} bytes");
}

/// A dictionary that a tint transform fills for the colors between two stops is as small as before
/// once they are worked out, and counts for no more.
#[test]
fn a_dictionary_filled_between_the_stops_counts_as_before() {
    let held = |value: &str| {
        let before = live_bytes();
        // Red goes from 1 to 0, so only the colors in the middle fill the dictionary.
        let src = format!(
            "/d 1 dict def << /ShadingType 2 /ColorSpace [/DeviceN [(Navy Ink) cvn (Moss Ink) cvn] /DeviceRGB \
             {{ pop dup 0.4 gt 1 index 0.6 lt and {{ 0 1 2000 {{ {value} }} for }} if 0 0 }}] /Coords [0 0 100 0] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0] /C1 [0 1] /N 1 >> >> shfill"
        );
        let (mut it, end) = ran(&src);
        assert_eq!(end, Ok(()), "{value}");
        assert!(!it.out.warnings.iter().any(|w| w == super::graphics::CURVES_CUT), "{value}: {:?}", it.out.warnings);
        let held = live_bytes() - before;
        it.release();
        held
    };
    // The table for the 2,000 entries takes about 100 KB.
    let (filled, unchanged) = (held("d exch 1 put"), held("d length pop pop"));
    assert!(filled < unchanged + 10_000, "{filled} and {unchanged} bytes");
}

/// The gradient the program paints in counts once for as long as it does, however it was set, and
/// stops counting when another paint replaces it, also after `gsave` and `grestore`.
#[test]
fn the_current_paint_counts_until_it_is_replaced() {
    let held = |then: &str| {
        let before = live_bytes();
        let src = format!("{GRADIENT} {then}");
        let (mut it, end) = ran(&src);
        assert_eq!(end, Ok(()), "{then}");
        let held = live_bytes() - before;
        it.release();
        held
    };
    let gray = held("0 setgray");
    let gradient = held("");
    assert!(gradient > gray + 100_000, "{gradient} and {gray} bytes");
    for then in ["gsave grestore", "gsave 0 setgray grestore", "gstate 0 setgray setgstate"] {
        assert_eq!(held(then), gradient, "{then}");
    }
    for then in ["gsave grestore 0 setgray", "gsave 0 setgray grestore 0 setgray", "gstate setgstate 0 setgray"] {
        assert_eq!(held(then), gray, "{then}");
    }
}

/// Type whose characters all move by the same amount is one run with one copy of its paint: the run
/// it was set in before its tracking was known doesn't count besides it.
#[test]
fn a_run_replaced_by_its_tracked_runs_does_not_count() {
    let taken = |drawing: &str| {
        let src = format!("{GRADIENT} /Helvetica findfont 10 scalefont setfont 0 0 moveto {drawing}");
        let (mut it, end) = ran(&src);
        assert_eq!(end, Ok(()), "{drawing}");
        // The most the program could still ask for.
        let (mut least, mut most) = (0usize, 1usize << 30);
        while least < most {
            let n = least + (most - least).div_ceil(2);
            // Bytes refused aren't counted: only those given are given back.
            if it.alloc(n).is_ok() {
                it.unalloc(n);
                least = n;
            } else {
                most = n - 1;
            }
        }
        it.release();
        (1 << 30) - least
    };
    let none = taken("");
    let copy = taken("(aa) show") - none;
    assert!(copy > 100_000, "{copy} bytes");
    for (drawing, runs) in [("(aa) [9 9] xshow", 1), ("(aa) [9 20] xshow", 2)] {
        let bytes = taken(drawing) - none;
        // To the nearest copy: the string and the widths take a few bytes.
        assert_eq!((bytes + copy / 2) / copy, runs, "{drawing}: {bytes} bytes, {copy} a copy");
    }
}

/// Art in a plain color is still drawn when an image left out has used up the memory.
#[test]
fn a_plain_color_needs_none_of_the_memory() {
    let (mut it, end) = ran("");
    assert_eq!(end, Ok(()));
    assert!(it.alloc(usize::MAX).is_err());
    assert_eq!(it.keep(0), Ok(()));
    it.release();
}

/// Copying the gradient painted in is charged by its bytes, also when the copy is dropped at once,
/// so a loop of such copies runs out of the operation budget. So is each run of type that a string
/// is split into, and the name of the ink an image mask is painted in.
#[test]
fn copying_a_gradient_is_charged() {
    let count = |copies: &str| spent(&format!("{GRADIENT} /Helvetica findfont 10 scalefont setfont {copies} false"), false);
    let without = count("");
    // Each character moves by another amount than the one before it, so it is a run of its own.
    let split = format!("0 0 moveto 2 {{ ({}) [{}] xshow }} repeat", "ab".repeat(25), "10 20 ".repeat(25));
    for copies in [
        "100 { 0 0 9 9 rectfill } repeat",
        &split,
        "100 { gsave grestore } repeat",
        "100 { gstate pop } repeat",
        "gstate dup 100 { dup currentgstate pop } repeat pop pop",
        "gstate 100 { dup setgstate } repeat pop",
        "100 { 0 0 moveto 9 9 lineto strokepath newpath } repeat",
        "100 { (A) stringwidth pop pop } repeat",
        // The state an open `save` saved stays saved: each of these copies it.
        "save 200 { grestore } repeat pop",
        "save 200 { grestoreall } repeat pop",
    ] {
        let copying = count(copies) - without;
        assert!(copying > 60_000, "{copies}: {copying} operations");
    }
    // An ink with a name of `name` characters, up to the 1,024 that aren't shortened.
    let masks = |name: usize, n: usize| {
        let ink = format!("/I [/Separation {name} string cvn /DeviceGray {{ 1 exch sub }}] def I setcolorspace 1 setcolor");
        spent(&format!("{ink} {n} {{ 1 1 true [1 0 0 1 0 0] {{ <80> }} imagemask }} repeat false"), false)
    };
    // Only the masks differ, 200 of them against 100, and what they take more with the long name.
    let hundred = |name: usize| masks(name, 200) - masks(name, 100);
    let copying = hundred(1024) - hundred(1);
    assert!(copying >= 100 * 1024 / 256, "{copying} operations");
}

/// A name a program drops stops counting, so a text of one long name can run any number of times,
/// also when the program keeps more than half of its memory. A name that is read again and is still
/// there counts once.
#[test]
fn dropped_names_stop_counting() {
    let text = |first: u8| format!("/s 60001 string def 0 1 60000 {{ s exch 65 put }} for s 0 {first} put");
    let (literal, executable) = (text(b'/'), text(b'A'));
    for src in [
        format!("{literal} 1000 {{ s cvx exec pop }} repeat"),
        format!("{literal} /k 44 array def 0 1 43 {{ k exch s cvx exec put }} for 1000 {{ s cvx exec pop }} repeat"),
        format!("{executable} 1000 {{ s token pop pop pop }} repeat"),
        format!("{executable} /e s token pop exch pop def 1000 {{ (//e) token pop pop pop }} repeat"),
    ] {
        let before = live_bytes();
        let (mut it, end) = with_live_limit(4 << 20, || ran(&src));
        assert_eq!(end, Ok(()), "{src}");
        it.release();
        drop(it);
        assert_eq!(live_bytes(), before, "{src}");
    }
}

/// What a program holds is limited for each chunk of it. One of more chunks runs where there is memory for
/// it, and else ends with an error that names the memory.
#[cfg(not(target_family = "wasm"))]
#[test]
fn what_a_program_holds_is_limited_for_each_chunk_of_it() {
    // About 6.5 MB, and 60 bytes of program.
    let program = "/a 100 array def 0 1 99 { a exch 65535 string put } for 1 pop 1 pop";
    let too_much = Err(PsError::Limit("the program uses too much memory"));
    for (chunk, free, expected) in
        [(1 << 20, Some(1 << 40), too_much.clone()), (10, None, too_much), (10, Some(1 << 40), Ok(())), (10, Some(0), Err(NO_MEMORY))]
    {
        let (mut it, end) = with_free(free, None, || with_art_chunk(chunk, || with_live_limit(4 << 20, || ran(program))));
        assert_eq!(end, expected, "chunks of {chunk} bytes, {free:?} bytes free");
        it.release();
    }
}

/// What a file draws is limited for each chunk of it. Without memory for more than one chunk draws, a
/// warning names the memory.
#[cfg(not(target_family = "wasm"))]
#[test]
fn what_a_file_draws_is_limited_for_each_chunk_of_it() {
    let node = || Node::path(NodeId(1), PathData::default(), Appearance::default());
    for (chunks, free, note) in
        [(1, Some(1 << 40), Some(TOO_MUCH)), (2, Some(1 << 40), None), (2, Some(0), Some(NO_MEMORY_FOR_ART)), (3, Some(1 << 40), None)]
    {
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut out = Out::new(Document::new(100.0, 100.0), Affine::IDENTITY, page).in_chunks(Chunks::of(chunks, 1));
        out.elements = 1 << 24;
        out.elements += 1;
        let drawn = with_free(free, None, || out.push(node(), &[])).is_some();
        assert_eq!((drawn, out.warnings), (note.is_none(), note.map(String::from).into_iter().collect()), "{chunks} chunks, {free:?} bytes free");
    }
}

/// A program without an end stops at the first object there is no room for, with one warning, and what it
/// drew before stays. Each row leaves room for two of its objects.
#[test]
fn a_program_ends_at_the_first_object_there_is_no_room_for() {
    let most = SavedSize::MOST;
    let square = "{0 0 10 10 rectfill} loop";
    let clipped = "{gsave 0 0 50 50 rectclip 0 0 10 10 rectfill grestore} loop";
    let caught = "{{0 0 10 10 rectfill} stopped pop} loop";
    // What follows the object there is no room for is not read.
    let broken = "0 0 10 10 rectfill 0 0 10 10 rectfill 0 0 10 10 rectfill (";
    let rows: [(&str, usize, SavedSize); _] = [
        (square, (1 << 24) - 10, SavedSize::default()),
        (broken, (1 << 24) - 10, SavedSize::default()),
        (caught, (1 << 24) - 10, SavedSize::default()),
        (square, 0, SavedSize { objects: most.objects - 2, anchors: 0 }),
        (square, 0, SavedSize { objects: 0, anchors: most.anchors - 10 }),
        // A group, its clipping path and the square.
        (clipped, 0, SavedSize { objects: most.objects - 7, anchors: 0 }),
    ];
    for (program, elements, saved) in rows {
        let page = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
        let out = Out::new(Document::new(100.0, 100.0), page, Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut it = Interp::new(program.as_bytes(), GState::default(), out);
        (it.out.elements, it.out.saved) = (elements, saved);
        let end = it.run();
        assert_eq!((end, it.out.drawn.len()), (Ok(()), 2), "{program}, {elements} elements, {saved:?}");
        assert_eq!(it.out.warnings, [TOO_MUCH], "{program}, {elements} elements, {saved:?}");
        it.release();
    }
}

/// Glyphs that had room stay when the group around them has none.
#[test]
fn glyphs_stay_when_there_is_no_room_for_their_group() {
    let program = "/T3 << /FontType 3 /FontMatrix [1 0 0 1 0 0] /FontBBox [0 0 20 20] /Encoding 256 array \
        /BuildChar {pop pop 30 0 setcharwidth 0 0 20 20 rectfill} >> dup /Encoding get 0 1 255 {1 index exch /a put} for pop \
        definefont pop /T3 findfont setfont 5 5 moveto (abc) show {0 0 10 10 rectfill} loop";
    let page = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
    let out = Out::new(Document::new(100.0, 100.0), page, Rect::new(0.0, 0.0, 100.0, 100.0));
    let mut it = Interp::new(program.as_bytes(), GState::default(), out);
    it.out.saved = SavedSize { objects: SavedSize::MOST.objects - 3, anchors: 0 };
    assert_eq!(it.run(), Ok(()));
    let kept: Vec<_> = it.out.drawn.iter().map(|(_, n)| (n.name.as_deref(), n.children().map(Vec::len))).collect();
    assert_eq!(kept, [(Some("abc"), Some(3))]);
    assert_eq!(it.out.warnings, [TOO_MUCH]);
    it.release();
}

/// An operator that fails after an object without room ends the program as one that doesn't fail does.
#[test]
fn an_operator_that_fails_past_the_room_for_art_ends_the_program() {
    for (full, expected) in [(true, PsError::Quit), (false, PsError::Ps("stackunderflow", "pop".into()))] {
        let out = Out::new(Document::new(100.0, 100.0), Affine::IDENTITY, Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut it = Interp::new(b"", GState::default(), out);
        it.out.full = full;
        assert_eq!(it.op(Op::Pop), Err(expected), "full: {full}");
        it.release();
    }
}

/// An object too far away is not in the document, so it takes none of the room for objects and anchors.
#[test]
fn an_object_too_far_away_takes_no_room() {
    let square = |x: f64| Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art());
    let mut out = Out::new(Document::new(100.0, 100.0), Affine::IDENTITY, Rect::new(0.0, 0.0, 100.0, 100.0));
    out.saved = SavedSize { objects: SavedSize::MOST.objects - 1, anchors: 0 };
    assert_eq!([5e6, 0.0, 0.0].map(|x| out.push(square(x), &[]).is_some()), [false, true, false]);
    assert_eq!(out.warnings, [FAR_AWAY, TOO_MUCH]);
}

/// An object that is no path has no anchors in the document, so it takes none of the room for anchors.
#[test]
fn an_image_takes_no_room_for_anchors() {
    let image = "10 10 scale 2 2 8 [2 0 0 -2 0 2] {<00ffff00>} image";
    assert_eq!(super::tests::run_looking(image, |it| (it.out.drawn.len(), it.out.saved)), (1, SavedSize { objects: 1, anchors: 0 }));
}

/// The objects and anchors counted for what a program draws are at least those of the document made of it.
#[test]
fn clips_pattern_cells_and_masks_count_toward_what_a_file_may_draw() {
    let pattern = "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 \
        /PaintProc {pop 0 0 4 4 rectfill 1 0 0 setrgbcolor 5 5 4 4 rectfill} >> matrix makepattern setpattern 0 0 60 60 rectfill";
    let clip = "gsave 0 0 50 50 rectclip 0 0 10 10 rectfill 20 20 10 10 rectfill grestore";
    let masked = "/DeviceCMYK setcolorspace 30 20 scale << /ImageType 4 /Width 2 /Height 1 /BitsPerComponent 8 /Decode [0 1 0 1 0 1 0 1] \
        /ImageMatrix [2 0 0 -1 0 1] /DataSource <0a141e28 00667f08> /MaskColor [10 20 30 40] >> image";
    // The pattern's two squares and the square it fills, a group, its clipping path and two squares, and an image
    // and its opacity mask.
    let both = format!("{clip} {pattern}");
    // The procedure of `kshow` draws a square and clips what follows to a smaller box. Its two squares are put after
    // the three glyphs. The second glyph, the third one and the second square each start a group with its clipping
    // path.
    let kerned = "/T3 << /FontType 3 /FontMatrix [1 0 0 1 0 0] /FontBBox [0 0 20 20] /Encoding 256 array \
        /BuildChar {pop pop 30 0 setcharwidth 0 0 20 20 rectfill} >> dup /Encoding get 0 1 255 {1 index exch /a put} for pop \
        definefont pop /T3 findfont setfont /side 100 def 5 5 moveto \
        {pop pop 0 0 5 5 rectfill currentpoint /side side 10 sub def 0 0 side side rectclip moveto} (abc) kshow";
    for (body, objects) in [(pattern, 3), (clip, 4), (both.as_str(), 7), (masked, 2), (kerned, 11)] {
        let saved = super::tests::run_looking(body, |it| it.out.saved);
        let document = super::tests::read(body).document;
        let (held, anchors) = document.native_read_size();
        let held = held - document.layers.len();
        assert!(objects <= held && held <= saved.objects, "{body}: {objects}, {held}, {saved:?}");
        assert!(anchors <= saved.anchors, "{body}: {anchors}, {saved:?}");
    }
}

/// An outline can cross the first chunk's limit. A line drawn at its mean weight warns why its outline was left out.
#[cfg(not(target_family = "wasm"))]
#[test]
fn the_note_for_a_mean_weight_names_the_outline_limit() {
    use vectorcraft_doc::stroke_geometry::stretched::{MAX_OUTLINED, MEAN_WEIGHTS, MEAN_WEIGHTS_MEMORY};

    let src = b"1 3 scale 1 setlinewidth 10 5 moveto 15 25 lineto 20 5 lineto stroke";
    for (chunk, outlined, free, expected) in [
        (src.len() as u64, MAX_OUTLINED, 0, Some(MEAN_WEIGHTS)),
        (src.len() as u64, MAX_OUTLINED - 1, 0, None),
        (1, MAX_OUTLINED - 1, 0, Some(MEAN_WEIGHTS_MEMORY)),
        (1, MAX_OUTLINED - 1, 1 << 40, None),
    ] {
        let (mut it, end) = with_free(Some(free), None, || {
            with_art_chunk(chunk, || {
                let page = Rect::new(0.0, 0.0, 100.0, 100.0);
                let out = Out::new(Document::new(100.0, 100.0), Affine::IDENTITY, page);
                let mut it = Interp::new(src, GState::default(), out);
                it.out.outlined = outlined;
                let end = it.run();
                (it, end)
            })
        });
        assert_eq!(end, Ok(()));
        if outlined < MAX_OUTLINED {
            assert!(it.out.outlined > MAX_OUTLINED, "the line's outline crosses the first chunk");
        } else {
            assert_eq!(it.out.outlined, outlined, "the outline was skipped at the file's limit");
        }
        assert_eq!(it.out.warnings, expected.map(String::from).into_iter().collect::<Vec<_>>());
        it.release();
    }
}

/// The table of an Indexed color space, from a string or a procedure, and the names of a DeviceN
/// space's inks count for as long as a graphics state holds the space, and not against the limit after
/// that.
#[test]
fn the_color_spaces_a_program_holds_are_counted() {
    let table = ("/s 98304 string def", "[/Indexed /DeviceRGB 4095 s]", 60);
    let made = ("/p { pop 0 0 0 } def", "[/Indexed /DeviceRGB 4095 /p load]", 60);
    let inks = ("/n 1000 string def", "[/DeviceN [32 { n } repeat] /DeviceGray { 31 { pop } repeat }]", 200);
    for (operands, space, times) in [table, made, inks] {
        // About 98 KB, 98 KB and 33 KB each time.
        let program = |then: &str| format!("{operands} {times} {{ {space} setcolorspace gstate {then} }} repeat");
        let held = program("");
        let (mut it, end) = with_live_limit(4 << 20, || ran(&held));
        assert_eq!(end, Err(PsError::Limit("the program uses too much memory")), "{held}");
        it.release();
        let dropped = program("pop");
        let (mut it, end) = with_live_limit(4 << 20, || ran(&dropped));
        assert_eq!(end, Ok(()), "{dropped}");
        it.release();
    }
}

/// The lists of the spot inks used keep the name of each new ink, which counts for the program's
/// memory once, however often the ink is used. A pattern that paints in an ink is listed with it.
#[test]
fn the_names_of_the_spot_inks_used_are_counted() {
    let memory = |src: &str| {
        let (mut it, end) = ran(src);
        assert_eq!(end, Ok(()), "{src}");
        let used = it.used().0;
        it.release();
        used
    };
    // Twenty names of 1,000 characters, which aren't shortened, each different when `ink` puts the
    // loop's number in it.
    let inks =
        |ink: &str, op: &str| memory(&format!("0 1 19 {{ /n 1000 string def n 0 3 -1 roll {ink} [/Separation n cvn /DeviceGray {{ }}] {op} }} for"));
    let each = inks("put", "setcolorspace") - inks("put", "pop");
    assert!(each >= 20 * 2_000, "{each} bytes");
    let same = inks("pop pop pop", "setcolorspace") - inks("pop pop pop", "pop");
    assert!((2_000..4_000).contains(&same), "{same} bytes");
    // Twenty tints of one ink, whose name has `name` characters, each with a cell that `paint` draws.
    let tints = |name: usize, paint: &str| {
        memory(&format!(
            "/n {name} string cvn def /P << /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5 \
             /PaintProc {{ pop {paint} }} >> matrix makepattern def \
             [/Pattern [/Separation n /DeviceGray {{ }}]] setcolorspace 0 1 19 {{ 20 div P setcolor }} for"
        ))
    };
    // The rectangle and the list have a copy of the name. The string, the name made of it and the two
    // lists of inks take six more.
    let longer = |paint: &str| tints(1000, paint) - tints(1, paint);
    let drawn = longer("0 0 4 4 rectfill");
    assert!(drawn >= (2 * 20 + 6) * 999, "{drawn} bytes");
    // A pattern with an empty cell isn't listed.
    let empty = longer("");
    assert!(empty < 20 * 999, "{empty} bytes");
}

/// The text of an ink's name, one the scanner made or one made of a string, counts once, however many
/// color spaces hold it.
#[test]
fn an_ink_name_counts_once() {
    for name in [format!("/{}", "A".repeat(1000)), "1000 string cvn".into()] {
        let program =
            format!("/n {name} def 200 {{ [/DeviceN [32 {{ n }} repeat] /DeviceGray {{ 31 {{ pop }} repeat }}] setcolorspace gstate }} repeat");
        // Counted for each ink of each space, the name would take 6.4 MB.
        let (mut it, end) = with_live_limit(4 << 20, || ran(&program));
        assert_eq!(end, Ok(()), "{name}");
        it.release();
    }
}

/// Finding a font by a name longer than a font's name can be is charged for each time the name is
/// read. The type set in it has no copy of that name, so each `show` counts as much as in any font.
#[test]
fn finding_a_font_by_a_long_name_is_charged_for_reading_it() {
    // The memory and the operations a program that sets type in `font` takes.
    let used = |font: &str, drawing: &str| {
        let src = format!("/n 60000 string def 0 1 59999 {{ n exch 65 put }} for {font} findfont 10 scalefont setfont 0 0 moveto {drawing}");
        let (mut it, end) = ran(&src);
        assert_eq!(end, Ok(()), "{drawing}");
        let used = it.used();
        it.release();
        used
    };
    let (long, normal) = (used("n", ""), used("/Helvetica", ""));
    assert!(long.1 - normal.1 >= 2 * 60_000, "{} operations", long.1 - normal.1);
    for font in ["n", "/Helvetica"] {
        assert_eq!(used(font, "20 { (A) show } repeat").0, used(font, "10 { (A) show } repeat").0, "{font}");
    }
}

/// A limit that only the last operation goes past ends the program with its error, not as if it
/// had run to its end.
#[test]
fn a_limit_passed_at_the_end_of_the_program_is_an_error() {
    // What the interpreter holds before the program makes anything.
    let before = live_bytes();
    let (mut it, end) = ran("");
    assert_eq!(end, Ok(()));
    let empty = live_bytes() - before;
    it.release();
    drop(it);
    for (src, expected) in [("", Ok(())), ("gstate", Err(PsError::Limit("the program uses too much memory")))] {
        let (mut it, end) = with_live_limit(empty, || ran(src));
        assert_eq!(end, expected, "{src}");
        it.release();
    }
    // The operations run out in the filters of an image read at a lower resolution, which is then
    // left out.
    for filters in ["/RunLengthDecode filter", "/ASCIIHexDecode filter /LZWDecode filter"] {
        let operands = format!("0 1 20000 {{ pop }} for 10000 10000 8 [1 0 0 1 0 0] currentfile {filters}");
        let (mut it, end) = ran(&operands);
        assert_eq!(end, Ok(()), "{filters}");
        let used = max_ops() + 64 * operands.len() as u64 - it.ops_left();
        it.release();
        let src = format!("{operands} image");
        // Each run of a filter costs 256 operations.
        let (mut it, end) = with_ops_limit(used + 100 - 64 * src.len() as u64, || ran(&src));
        assert_eq!(end, Err(PsError::Limit("the program runs too long")), "{filters}");
        it.release();
    }
}

/// Objects a program dropped no longer count, those that held themselves included once the
/// interpreter is done.
#[test]
fn dropped_objects_stop_counting() {
    let src = "100000 { [ 1 2 3 4 ] pop << /A 1 >> pop 8 string pop gstate pop } repeat \
               /a 1 array def a 0 a put /d 1 dict def d /d d put gstate setgstate";
    let before = live_bytes();
    let (mut it, end) = with_live_limit(4 << 20, || ran(src));
    assert_eq!(end, Ok(()));
    assert!(live_bytes() > before);
    it.release();
    drop(it);
    assert_eq!(live_bytes(), before);
}

/// `eq` compares files, graphics state objects and `save`s by identity.
#[test]
fn files_and_graphics_states_equal_themselves() {
    for (src, expected) in [
        ("currentfile currentfile eq", true),
        ("currentfile dup cvx eq", true),
        ("<00> /ASCIIHexDecode filter <00> /ASCIIHexDecode filter eq", false),
        ("currentfile <00> /ASCIIHexDecode filter eq", false),
        ("gstate dup eq", true),
        ("gstate gstate eq", false),
        ("save dup eq", true),
        ("save save eq", false),
        ("gstate null eq", false),
    ] {
        let (mut it, end) = ran(src);
        assert_eq!(end, Ok(()), "{src}");
        assert!(matches!(it.stack.last(), Some(Obj::Bool(same)) if *same == expected), "{src}");
        it.release();
    }
}

/// `currentfile` gives the same file each time, not a new object for each operation.
#[test]
fn currentfile_is_one_file() {
    let (it, end) = ran("currentfile currentfile");
    assert_eq!(end, Ok(()));
    assert!(matches!(it.stack.as_slice(), [Obj::File { stream: a, .. }, Obj::File { stream: b, .. }] if Rc::ptr_eq(a, b)));
}
