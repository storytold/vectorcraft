//! What the objects a program holds and the filters it runs count for: the memory of strings,
//! arrays, dictionaries and graphics states for as long as they live, and the work of a filter
//! also when it fails.

use std::rc::Rc;

use craft_geom::{Affine, Rect};
use vectorcraft_doc::Document;

use super::graphics::{GState, Out};
use super::interp::{Interp, max_ops, with_live_limit};
use super::obj::{Obj, PsError, Res, live_bytes};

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

/// What a program holds counts for its memory however it was made: entries added to a dictionary,
/// arrays and dictionaries built from operands, and the objects themselves when they are empty.
#[test]
fn what_a_program_holds_is_limited() {
    let keep = |n: usize, made: &str| format!("/k {n} array def 0 1 {} {{ k exch {made} put }} for", n - 1);
    for program in [
        "/d 1 dict def 0 1 200000 { d exch 0 put } for".to_string(),
        "0 1 200000 { dup def } for".to_string(),
        keep(4000, "[ 0 1 100 { } for ]"),
        keep(4000, "0 1 100 { } for 101 packedarray"),
        keep(2000, "<< 0 1 199 { dup } for >>"),
        format!("/a 1 dict def 0 1 199 {{ a exch 0 put }} for {}", keep(2000, "a 1 dict copy")),
        keep(100_000, "1 dict"),
        keep(100_000, "0 string"),
        keep(100_000, "gstate"),
    ] {
        let (mut it, end) = with_live_limit(4 << 20, || ran(&program));
        assert_eq!(end, Err(PsError::Limit("the program uses too much memory")), "{program}");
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

/// `currentfile` gives the same file each time, not a new object for each operation.
#[test]
fn currentfile_is_one_file() {
    let (it, end) = ran("currentfile currentfile");
    assert_eq!(end, Ok(()));
    assert!(matches!(it.stack.as_slice(), [Obj::File { stream: a, .. }, Obj::File { stream: b, .. }] if Rc::ptr_eq(a, b)));
}
