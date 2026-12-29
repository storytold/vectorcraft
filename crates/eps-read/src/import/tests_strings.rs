//! `token` on a string, `search` and `anchorsearch` (PLRM 3rd ed., pp. 702-703, 655 and 529) read
//! their strings in place. The tests run them next to reference readers that copy the strings
//! first, on the same operands in the same interpreter state: the operand stack, the error and the
//! operations spent must agree. The operators that compare strings, look them up as keys or copy
//! them count their bytes against the operation budget.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use craft_geom::{Affine, Rect};
use vectorcraft_doc::Document;

use super::graphics::{GState, Out};
use super::interp::Interp;
use super::lex::Lexer;
use super::obj::{Key, Obj, Op, PsError, Res, Shared, VALUES_COPIED};

/// An interpreter that has run `src`, with the operands it left.
pub(super) fn after(src: &[u8]) -> Interp<'_> {
    let mut doc = Document::new(100.0, 100.0);
    doc.layers.clear();
    let page = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
    let mut it = Interp::new(src, GState::default(), Out::new(doc, page, Rect::new(0.0, 0.0, 100.0, 100.0)));
    assert_eq!(it.run(), Ok(()), "{}", String::from_utf8_lossy(src));
    it
}

/// The reference `token`: the string copied before it is scanned.
fn token_by_copy(it: &mut Interp) -> Res {
    match it.pop()? {
        Obj::Str(s) => {
            let bytes = s.to_vec();
            let mut lex = Lexer::new(&bytes);
            let o = lex.next();
            let read = if let Ok(Some(_)) = &o { bytes.len() - lex.data().len() } else { bytes.len() };
            it.spend((read / 256) as u64)?;
            let Some(o) = o? else { return it.push(Obj::Bool(false)) };
            let o = it.scanned(o, lex.immediate)?;
            let used = bytes.len() - lex.data().len();
            it.push_interval(Obj::Str(s), used, bytes.len() - used)?;
            it.push(o)?;
        }
        Obj::File { stream: f, .. } => {
            let (o, immediate) = it.next_in(&f)?;
            let Some(o) = o else { return it.push(Obj::Bool(false)) };
            let o = it.scanned(o, immediate)?;
            it.push(o)?;
        }
        _ => return Err(PsError::Ps("typecheck", "token".into())),
    }
    it.push(Obj::Bool(true))
}

/// The reference `search` and `anchorsearch`: both strings copied before they are compared.
fn search_by_copy(it: &mut Interp, op: Op) -> Res {
    let seek = it.pop_str()?.to_vec();
    let s = it.pop_str()?;
    let text = s.to_vec();
    it.spend((text.len() / 64) as u64)?;
    let at = if op == Op::Search { super::lex::find(&text, &seek) } else { text.starts_with(&seek).then_some(0) };
    match at {
        Some(i) => {
            let o = Obj::Str(s);
            if op == Op::Search {
                it.push_interval(o.clone(), i + seek.len(), text.len() - i - seek.len())?;
                it.push_interval(o.clone(), i, seek.len())?;
                it.push_interval(o, 0, i)?;
            } else {
                it.push_interval(o.clone(), seek.len(), text.len() - seek.len())?;
                it.push_interval(o, 0, seek.len())?;
            }
            it.push(Obj::Bool(true))?;
        }
        None => {
            it.push(Obj::Str(s))?;
            it.push(Obj::Bool(false))?;
        }
    }
    Ok(())
}

fn by_copy(it: &mut Interp, op: Op) -> Res {
    if op == Op::Token { token_by_copy(it) } else { search_by_copy(it, op) }
}

/// The error's name, or the limit reached.
fn outcome(r: Res) -> Result<(), String> {
    r.map_err(|e| match e {
        PsError::Ps(name, _) => name.to_string(),
        e => format!("{e:?}"),
    })
}

/// Everything the operator left: the operand stack with each string's storage, offset and length,
/// and the operations spent.
fn state(it: &Interp) -> (String, u64) {
    (format!("{:?}", it.stack), it.ops_left())
}

/// Run `op` on the operands `src` leaves, in place and by copy, `steps` times (a walk that feeds
/// each call the string the last one left), and check that the two agree after every call.
fn agree(src: &str, op: Op, steps: usize) {
    let (mut new, mut old) = (after(src.as_bytes()), after(src.as_bytes()));
    // `search` and `anchorsearch` look for the same string on each call.
    let seeks = [new.stack.last().cloned(), old.stack.last().cloned()];
    for step in 0..steps {
        let (a, b) = (outcome(new.op(op)), outcome(by_copy(&mut old, op)));
        assert_eq!(a, b, "{src} {op:?}, call {step}");
        assert_eq!(state(&new), state(&old), "{src} {op:?}, call {step}");
        // Keep walking while the operator answered true, with the string it left.
        let more = matches!(new.stack.last(), Some(Obj::Bool(true)));
        if a.is_err() || !more {
            break;
        }
        for (it, seek) in [&mut new, &mut old].into_iter().zip(&seeks) {
            it.stack.pop();
            // `token` leaves the rest under the object; `search` leaves it under match and pre
            // (and `anchorsearch` under the match).
            let keep = it.stack.len() - if op == Op::Search { 2 } else { 1 };
            it.stack.truncate(keep);
            // The string to look for again, or the file `token` reads on from.
            if op != Op::Token || matches!(seek, Some(Obj::File { .. })) {
                it.stack.extend(seek.clone());
            }
        }
    }
    new.release();
    old.release();
}

#[test]
fn token_and_search_agree_with_copying_readers() {
    let tokens = [
        "()",
        "(   )",
        "(\r\n\t )",
        "(12)",
        "(12 34)",
        "(12   34)",
        "(12\r\n34)",
        "(/x {a b} (s) <41> 1.5 x)",
        "(1 {)",
        "(  [ 1 ] )",
        "/x 7 def (//x {//x} y)",
        "(xx12 34 56) 2 7 getinterval",
        "(%comment only)",
        "5",
        "(12 /x {a}) /ReusableStreamDecode filter",
        "currentfile",
    ];
    for src in tokens {
        agree(src, Op::Token, 16);
    }
    let searches = [
        "(abcabc) (bc)",
        "(abc) (x)",
        "(abc) ()",
        "() ()",
        "() (a)",
        "(ab) (abc)",
        "(a\nb\nc\n) (\n)",
        "/s (aa) def s s",
        "(xxab cd ef) 2 8 getinterval ( )",
        "(abc) 5",
        "5 (abc)",
    ];
    for src in searches {
        agree(src, Op::Search, 8);
        agree(src, Op::AnchorSearch, 8);
    }
    // Over the operation budget: the same error, with the same operands popped.
    let big = "/h 65536 string def h (\\001)";
    let (mut new, mut old) = (after(big.as_bytes()), after(big.as_bytes()));
    for it in [&mut new, &mut old] {
        let left = it.ops_left();
        assert_eq!(it.spend(left.saturating_sub(10)), Ok(()));
    }
    let (a, b) = (outcome(new.op(Op::Search)), outcome(by_copy(&mut old, Op::Search)));
    assert!(a.as_ref().is_err_and(|e| e.contains("too long")), "{a:?}");
    assert_eq!((a, state(&new)), (b, state(&old)));
    new.release();
    old.release();
}

/// The results share the string's storage: a write to the string after `token` or `search` shows
/// in what they left.
#[test]
fn token_and_search_results_see_later_writes() {
    let check = super::tests::check;
    check("/s (12 34) def s token pop pop /post exch def s 3 57 put post token pop exch pop 94 eq");
    check("/s (ab cd) def s ( ) search pop /pre exch def pop /post exch def s 0 120 put s 4 121 put pre (xb) eq post (cy) eq and");
    check("/s (ab cd) def s (ab) anchorsearch pop pop /post exch def s 4 122 put post ( cz) eq");
    check("/s (xx12 34) def s 2 5 getinterval token pop pop /post exch def s 5 57 put post token pop exch pop 94 eq");
}

/// `token` on a string, `search` and `anchorsearch` copy neither string.
#[test]
fn token_and_search_copy_no_string() {
    for (src, op) in [
        ("(12 34 56 78)", Op::Token),
        ("(abc def ghi) ( )", Op::Search),
        ("(abc def ghi) (xyz)", Op::Search),
        ("(abc def ghi) (abc)", Op::AnchorSearch),
        ("(abc def ghi) (def)", Op::AnchorSearch),
    ] {
        let mut it = after(src.as_bytes());
        VALUES_COPIED.with(|n| n.set(0));
        assert_eq!(it.op(op), Ok(()), "{src} {op:?}");
        assert_eq!(VALUES_COPIED.with(std::cell::Cell::get), 0, "{src} {op:?}");
        it.release();
    }
}

/// The operations `op` takes from the budget on the operands `src` leaves.
pub(super) fn cost(src: &str, op: Op) -> u64 {
    let mut it = after(src.as_bytes());
    let left = it.ops_left();
    assert_eq!(it.op(op), Ok(()), "{src} {op:?}");
    let spent = left - it.ops_left();
    it.release();
    spent
}

/// Operators that compare a string, look one up as a key or go through one count its bytes, one
/// operation for each 256, as `copy` and `search` do.
#[test]
fn operators_that_read_a_long_string_count_its_bytes() {
    // 65,536 bytes: white space, then the digit 1.
    let s = "/s 65536 string def s 65535 49 put";
    let once = 65536 / 256;
    for (operands, op, least) in [
        ("s s", Op::Eq, 2 * once),
        ("s dup length string copy s", Op::Eq, 2 * once),
        ("s s", Op::Ne, 2 * once),
        ("/x s", Op::Eq, once),
        ("s /x", Op::Eq, once),
        ("s s", Op::Gt, 2 * once),
        ("s s", Op::Ge, 2 * once),
        ("s s", Op::Lt, 2 * once),
        ("s s", Op::Le, 2 * once),
        ("1 dict s", Op::Known, once),
        ("1 dict dup s 1 put s", Op::Get, once),
        ("1 dict s 1", Op::Put, once),
        ("1 dict s", Op::Undef, once),
        ("mark s 1", Op::DictEnd, once),
        ("s 1", Op::Def, once),
        // These read the key in each dictionary of the stack too.
        ("s 1 def s", Op::Load, 2 * once),
        ("s 1", Op::Store, 2 * once),
        ("s", Op::Where, 2 * once),
        ("s", Op::Cvi, once),
        ("s", Op::Cvr, once),
        ("s 65536 string", Op::Cvs, once),
        ("s cvx", Op::Exec, once),
        ("s", Op::Token, once),
        ("s 1 dict", Op::DefineFont, once),
        ("s", Op::UndefineFont, once),
        ("s 1 /Form", Op::DefineResource, once),
        ("s /Form", Op::UndefineResource, once),
        ("s /Form", Op::ResourceStatus, once),
        ("s { pop } 8 string /Form", Op::ResourceForAll, once),
        // The search for the mark goes through 65,536 operands.
        ("mark 65536 { 0 } repeat", Op::SetUCacheParams, once),
    ] {
        let spent = cost(&format!("{s} {operands}"), op);
        assert!(spent >= least, "{operands} {op:?}: {spent} operations, not {least}");
    }
}

/// Reading a file's data, again after `resetfile` as well, counts its bytes, and so does a scan
/// that finds nothing: an unterminated string (`token`), or no `cleartomark` (`eexec`).
#[test]
fn operators_that_read_a_long_file_count_its_bytes() {
    let once = 65536 / 256;
    let file = |last: char| format!("/s 65536 string def s 65535 {} put /f s /ReusableStreamDecode filter def", last as u32);
    for (last, operands, op, least) in [
        ('1', "f", Op::Token, once),
        ('1', "f s", Op::ReadString, once),
        ('1', "f s", Op::ReadHexString, once),
        ('1', "f s", Op::ReadLine, once),
        ('1', "f cvx", Op::Exec, once),
        ('(', "s", Op::Token, once),
        ('(', "f", Op::Token, once),
        ('1', "f", Op::Eexec, 65536 / 64),
    ] {
        let src = format!("{} {operands}", file(last));
        let mut it = after(src.as_bytes());
        let left = it.ops_left();
        let broken = last == '(' || op == Op::Eexec;
        assert_eq!(it.op(op).is_err(), broken, "{last} {operands} {op:?}");
        let spent = left - it.ops_left();
        assert!(spent >= least, "{last} {operands} {op:?}: {spent} operations, not {least}");
        it.release();
    }
}

/// Copying a dictionary or an array, or going through its entries, counts one operation for each.
#[test]
fn operators_that_copy_a_large_dictionary_or_array_count_its_entries() {
    let d = "/d 1000 dict def 0 1 999 { d exch dup put } for";
    for (operands, op) in [
        ("d 1 dict", Op::Copy),
        ("d { pop pop exit }", Op::Forall),
        ("d 10", Op::ScaleFont),
        ("d matrix", Op::MakePattern),
        ("1000 array", Op::Aload),
    ] {
        let spent = cost(&format!("{d} {operands}"), op);
        assert!(spent >= 1000, "{operands} {op:?}: {spent} operations");
    }
}

/// Reading an array the program may give any length counts one operation for each 16 elements (the
/// number arrays of shadings, patterns and forms, a mesh's data, the widths of `xshow`), and copying
/// one (`putinterval`) one for each element.
#[test]
fn operators_that_go_through_a_long_array_count_its_elements() {
    let read = 65536 / 16;
    let a = "/a 65536 array def /f << /FunctionType 2 /Domain [0 1] /N 1 >> def \
             /sh << /ShadingType 2 /ColorSpace /DeviceGray /Coords a /Function f >> def";
    for (operands, op, least, broken) in [
        ("sh", Op::ShFill, read, false),
        ("<< /PatternType 2 /Shading sh >> matrix makepattern", Op::SetPattern, read, false),
        ("<< /BBox a /PaintProc { } >>", Op::ExecForm, read, false),
        ("/Helvetica findfont 10 scalefont setfont 0 0 moveto (a) a", Op::XShow, read, false),
        ("65536 array 0 a", Op::PutInterval, 65536, false),
        // The array holds no numbers: it is counted before that is found.
        ("<< /ShadingType 4 /ColorSpace /DeviceGray /DataSource a >>", Op::ShFill, read, true),
    ] {
        let src = format!("{a} {operands}");
        let mut it = after(src.as_bytes());
        let left = it.ops_left();
        assert_eq!(it.op(op).is_err(), broken, "{operands} {op:?}");
        let spent = left - it.ops_left();
        assert!(spent >= least, "{operands} {op:?}: {spent} operations, not {least}");
        it.release();
    }
}

/// Only the arrays that are read count: a long one under a key that the shading, function, pattern,
/// form or image doesn't use costs nothing, and the same one under a key it uses does.
#[test]
fn a_long_array_counts_only_where_it_is_read() {
    let read = 65536 / 16;
    let axial = |sh: &str, f: &str| {
        format!("<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] {sh} /Function << /FunctionType 2 /Domain [0 1] /N 1 {f} >> >>")
    };
    let stitched = |f: &str| {
        format!(
            "<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function << /FunctionType 3 /Domain [0 1] {f} \
             /Functions [<< /FunctionType 2 /Domain [0 1] /N 1 >>] >> >>"
        )
    };
    let sampled = |f: &str| {
        format!(
            "<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function << /FunctionType 0 /Domain [0 1] /Range [0 1] \
             /Size [2] /BitsPerSample 8 /DataSource <00ff> {f} >> >>"
        )
    };
    let by_function = |sh: &str| format!("<< /ShadingType 1 /ColorSpace /DeviceGray {sh} /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >>");
    let mesh = |sh: &str| {
        format!("<< /ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /DataSource () {sh} >>")
    };
    let selected = |sh: String| format!("<< /PatternType 2 /Shading {sh} >> matrix makepattern");
    let tiling = |more: &str| format!("<< /PatternType 1 /PaintType 1 {more} /XStep 9 /YStep 9 /PaintProc {{ pop }} >> matrix makepattern");
    let form = |more: &str| format!("<< {more} /PaintProc {{ pop }} >>");
    let image = |more: &str| format!("<< /Width 1 /Height 1 /BitsPerComponent 8 /ImageMatrix [1 0 0 1 0 0] /DataSource <00> {more} >>");
    for (unused, used, op) in [
        (axial("", "/Coords a"), axial("", "/C0 a"), Op::ShFill),
        (axial("", "/Encode a"), axial("", "/Domain a"), Op::ShFill),
        (axial("/Decode a", ""), axial("/Extend a", ""), Op::ShFill),
        (selected(axial("", "/Coords a")), selected(axial("", "/C1 a")), Op::SetPattern),
        (selected(axial("/Decode a", "")), selected(axial("/Extend a", "")), Op::SetPattern),
        (selected(axial("/Decode a", "")), selected(axial("/Background a", "")), Op::SetPattern),
        (stitched("/Bounds [] /Encode [0 1] /C0 a"), stitched("/Bounds [] /Encode a"), Op::ShFill),
        (sampled("/Bounds a"), sampled("/Decode a"), Op::ShFill),
        (by_function("/Decode a"), by_function("/Domain a"), Op::ShFill),
        (mesh("/Decode [0 1 0 1 0 1] /Domain a"), mesh("/Decode a"), Op::ShFill),
        (tiling("/BBox [0 0 9 9] /Coords a"), tiling("/BBox a"), Op::SetPattern),
        (form("/BBox [0 0 9 9] /Coords a"), form("/BBox a"), Op::ExecForm),
        (image("/ImageType 1 /MaskColor a"), image("/ImageType 4 /MaskColor a"), Op::Image),
        (image("/ImageType 1 /Encode a"), image("/ImageType 1 /Decode a"), Op::Image),
    ] {
        let spent = |operands: &str| {
            let src = format!("/a 65536 array def {operands}");
            let mut it = after(src.as_bytes());
            let left = it.ops_left();
            // A `BBox` that isn't four numbers is an error of the pattern, found once it is read.
            assert!(it.op(op).is_ok() || operands.contains("/BBox a"), "{operands} {op:?}");
            let spent = left - it.ops_left();
            it.release();
            spent
        };
        let (without, with) = (spent(&unused.replace(" a", " [0 1]")), spent(&unused));
        assert_eq!(without, with, "{unused} {op:?}");
        assert!(spent(&used) >= read, "{used} {op:?}");
    }
    // The ends of a gradient are read with its pattern: art painted with it doesn't read them again.
    let mask = |coords: &str| {
        let sh = format!("<< /ShadingType 2 /ColorSpace /DeviceGray /Coords {coords} /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >>");
        cost(&format!("/a 65536 array def {} setpattern 2 1 true [2 0 0 1 0 0] <40>", selected(sh)), Op::ImageMask)
    };
    assert_eq!(mask("a"), mask("[]"));
}

/// The most bytes the program may still ask for.
fn memory_left(it: &mut Interp) -> usize {
    let (mut least, mut most) = (0usize, 1usize << 31);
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
    least
}

/// A string's copy as a key counts against the memory budget only where something keeps it: a new
/// entry of a dictionary, a new font's name, or the changes `restore` undoes. Looking the key up,
/// or giving it another value, keeps no copy.
#[test]
fn string_keys_count_against_the_memory_budget_only_when_kept() {
    let once = 65536;
    for (operands, op, copies) in [
        ("1 dict s 1", Op::Put, 1),
        ("1 dict dup s 1 put s 2", Op::Put, 0),
        ("1 dict dup s 1 put save pop s 2", Op::Put, 1),
        ("s 1", Op::Def, 1),
        ("s 1 def s 2", Op::Def, 0),
        ("s 1", Op::Store, 1),
        ("s 1 def s 2", Op::Store, 0),
        ("1 dict dup s 1 put s", Op::Undef, 0),
        ("1 dict dup s 1 put save pop s", Op::Undef, 1),
        ("mark s 1", Op::DictEnd, 1),
        ("mark s 1 s 2", Op::DictEnd, 1),
        ("s 1 def s", Op::Load, 0),
        ("1 dict s", Op::Known, 0),
        // The font's name, and eight for the names in the `FontInfo` made for it.
        ("s", Op::FindFont, 9),
        ("s findfont pop s", Op::FindFont, 0),
        // The composite font's name, and its descendant's without the CMap's.
        ("70000 string dup 69985 (-UniJIS-UTF16-H) putinterval", Op::FindFont, 2),
        // Only the composite font's name when its descendant is defined, as a CIDFont or as a font.
        ("70000 string dup 69985 (-UniJIS-UTF16-H) putinterval dup 0 69985 getinterval 1 dict /CIDFont defineresource pop", Op::FindFont, 1),
        ("70000 string dup 69985 (-UniJIS-UTF16-H) putinterval dup 0 69985 getinterval 1 dict definefont pop", Op::FindFont, 1),
        ("s 1 dict", Op::DefineFont, 1),
        ("s findfont pop s 1 dict", Op::DefineFont, 1),
        ("s findfont pop s 1 dict dup /FontName /F put", Op::DefineFont, 0),
        ("s 1 /Form", Op::DefineResource, 1),
        ("s 1 /Form defineresource pop s 2 /Form", Op::DefineResource, 0),
        ("/x s", Op::ResourceStatus, 1),
        ("/x s resourcestatus pop /x s", Op::ResourceStatus, 0),
        ("/x 1 s defineresource pop /x s", Op::FindResource, 0),
        ("/F /Identity-H [s]", Op::ComposeFont, 1),
        ("s 1 dict /CIDFont defineresource pop /F /Identity-H [s]", Op::ComposeFont, 0),
    ] {
        let src = format!("/s {once} string def {operands}");
        let mut it = after(src.as_bytes());
        let left = memory_left(&mut it);
        assert_eq!(it.op(op), Ok(()), "{operands} {op:?}");
        let taken = left - memory_left(&mut it);
        // What else the operators make is smaller than one copy.
        assert_eq!(taken / once, copies, "{operands} {op:?}: {taken} bytes");
        it.release();
    }
}

/// A composite font counts the dictionary it is, its place among the fonts and the predefined CMap
/// made for it, so making fonts in a loop runs out of the memory budget.
#[test]
fn composite_fonts_count_their_dictionaries() {
    let defined = "/D 1 dict /CIDFont defineresource pop";
    let made = "/F /UniJIS-UTF16-H [/D]";
    // Nine entries for the font, and three for the CMap where it is made.
    for (operands, op, entries) in [("/F 1 dict [/D]", Op::ComposeFont, 9), (made, Op::ComposeFont, 12), ("/D-UniJIS-UTF16-H", Op::FindFont, 12)] {
        let src = format!("{defined} {operands}");
        let mut it = after(src.as_bytes());
        let left = memory_left(&mut it);
        assert_eq!(it.op(op), Ok(()), "{operands} {op:?}");
        let taken = left - memory_left(&mut it);
        // And the six numbers of the matrix.
        let least = entries * std::mem::size_of::<(Key, Obj)>() + 6 * std::mem::size_of::<Obj>();
        assert!(taken >= least, "{operands} {op:?}: {taken} bytes, not {least}");
        it.release();
    }
}

/// `composefont` over a CMap that doesn't exist makes no font, so it takes none of the memory budget.
#[test]
fn a_composite_font_that_is_not_made_counts_no_memory() {
    let mut it = after(b"65536 string /Missing [/A /B]");
    let left = memory_left(&mut it);
    assert!(matches!(it.op(Op::ComposeFont), Err(PsError::Ps("undefinedresource", _))));
    assert_eq!(left - memory_left(&mut it), 0);
    it.release();
}

/// `StartData` counts the bytes of a font's data once, where they are read.
#[test]
fn a_fonts_binary_data_is_counted_once() {
    let once = 65536 / 256;
    let spent = cost(&format!("4 dict begin (Binary) 65536 quit {}", "a".repeat(65536)), Op::StartData);
    assert!((once..once + once / 2).contains(&spent), "{spent} operations");
}

/// The charge is for long strings: comparing short ones, or using them as keys, costs what a
/// number does.
#[test]
fn short_strings_cost_no_more_than_numbers() {
    for (strings, numbers, op) in [
        ("(abc) (abd)", "1 2", Op::Eq),
        ("(abc) /abc", "1 2", Op::Ne),
        ("(abc) (abd)", "1 2", Op::Gt),
        ("1 dict (abc)", "1 dict 1", Op::Known),
        ("1 dict (abc) 1", "1 dict 1 1", Op::Put),
        ("(abc) 1", "1 1", Op::Def),
        ("(abc) 1", "1 1", Op::Store),
        ("(abc)", "1", Op::Where),
    ] {
        assert_eq!(cost(strings, op), cost(numbers, op), "{strings} {op:?}");
    }
}

/// `eq` compares strings byte by byte, and a name with a string by its text.
#[test]
fn eq_compares_strings_by_their_bytes() {
    let check = super::tests::check;
    check("(abc) (abc) eq (abc) (abd) ne and (ab) (abc) ne and () () eq and");
    check("/abc (abc) eq (abc) /abc eq and /abc (abd) ne and /abc /abc eq and");
    check("(\\377) (\\377) eq (\\377) (\\376) ne and");
    check("(\\377) cvn (\\377) eq");
    check("(abc) 1 ne 1 1.0 eq and (1) 1 ne and");
}

/// A Type 3 font's glyph name is at most 127 bytes long (PLRM 3rd ed., appendix B, table B.1): a
/// longer one in its `Encoding`, or given to `glyphshow`, is `.notdef`, and is not copied for each
/// character shown. A byte that isn't UTF-8 counts as one, not as the three of the U+FFFD it becomes.
#[test]
fn a_glyph_name_too_long_for_a_name_is_notdef() {
    let high = |n: usize| format!("({})", "\\377".repeat(n));
    let notdef = ".notdef".len();
    for (name, given) in [("127 string".to_string(), 127), ("128 string".to_string(), notdef), (high(127), 3 * 127), (high(128), notdef)] {
        for show in ["(\\001) stringwidth pop pop".to_string(), format!("0 0 moveto {name} cvn glyphshow")] {
            super::tests::check(&format!(
                "8 dict begin /FontName /T3 def /FontType 3 def /FontMatrix [0.001 0 0 0.001 0 0] def /FontBBox [0 0 1000 1000] def\n\
                 /Encoding 256 array def 0 1 255 {{ Encoding exch /.notdef put }} for Encoding 1 {name} cvn put\n\
                 /BuildGlyph {{ userdict /got 3 -1 roll put pop 600 0 setcharwidth }} def FontName currentdict end definefont pop\n\
                 /T3 findfont 50 scalefont setfont {show} got length {given} eq"
            ));
        }
    }
}

/// `glyphshow` finds the code of a name among the strings of an `Encoding` too, also one with a byte
/// that isn't UTF-8, which a name holds as U+FFFD.
#[test]
fn glyphshow_finds_a_string_in_the_encoding() {
    for name in ["(A)", "(\\377)"] {
        super::tests::check(&format!(
            "8 dict begin /FontName /T3 def /FontType 3 def /FontMatrix [0.001 0 0 0.001 0 0] def /FontBBox [0 0 1000 1000] def\n\
             /Encoding 256 array def 0 1 255 {{ Encoding exch /.notdef put }} for Encoding 1 {name} put\n\
             /BuildChar {{ userdict /got 3 -1 roll put pop 600 0 setcharwidth }} def FontName currentdict end definefont pop\n\
             /got -1 def /T3 findfont 50 scalefont setfont 0 0 moveto {name} cvn glyphshow got 1 eq"
        ));
    }
}

/// Looking a glyph name up compares it with the 256 entries of the `Encoding`, so it counts one
/// operation for each byte of the name.
#[test]
fn looking_a_glyph_name_up_counts_its_bytes() {
    let shown = |name: &str| {
        let font = "<< /FontType 3 /FontMatrix [0.001 0 0 0.001 0 0] /FontBBox [0 0 1000 1000] /Encoding 256 array /BuildChar { pop pop } >>";
        cost(&format!("/T3 {font} definefont 50 scalefont setfont 0 0 moveto /{name}"), Op::GlyphShow)
    };
    let (short, long) = (shown("a"), shown(&"a".repeat(127)));
    assert_eq!(long - short, 126);
}

/// The median of `runs`.
fn median(runs: &[Duration]) -> Duration {
    let mut sorted = runs.to_vec();
    sorted.sort();
    sorted.get(sorted.len() / 2).copied().unwrap_or_default()
}

/// What a walk records of each result: a string's length and first bytes, any other object whole.
fn mark(o: &Obj, h: &mut impl Hasher) {
    match o {
        Obj::Str(s) => {
            s.len().hash(h);
            s.borrow().iter().take(16).for_each(|b| b.hash(h));
        }
        o => format!("{o:?}").hash(h),
    }
}

/// Walk `data` with `op` and `seek` (none for `token`) until the operator answers false, by copy
/// or in place: how long it took, the calls made, and a hash of every result and of the operations
/// spent. The interpreter is made before the clock starts.
fn walk(data: &[u8], op: Op, seek: Option<&[u8]>, copy: bool) -> (Duration, usize, u64) {
    let mut it = after(b"");
    it.stack.push(Obj::Str(Shared::new(data.to_vec())));
    let mut calls = 0;
    let mut h = DefaultHasher::new();
    let start = Instant::now();
    loop {
        if let Some(seek) = seek {
            it.stack.push(Obj::Str(Shared::new(seek.to_vec())));
        }
        let r = if copy { by_copy(&mut it, op) } else { it.op(op) };
        assert_eq!(r, Ok(()));
        calls += 1;
        if !matches!(it.stack.pop(), Some(Obj::Bool(true))) {
            break;
        }
        let keep = it.stack.len() - if op == Op::Search { 2 } else { 1 };
        it.stack.iter().for_each(|o| mark(o, &mut h));
        it.stack.truncate(keep);
    }
    let took = start.elapsed();
    it.stack.iter().for_each(|o| mark(o, &mut h));
    it.ops_left().hash(&mut h);
    it.release();
    (took, calls, h.finish())
}

/// Time both readers on `data` in 7 runs, alternating which goes first, check that they leave the
/// same, and print every run and the medians.
fn compare(what: &str, data: &[u8], op: Op, seek: Option<&[u8]>) {
    let (mut old, mut new) = (vec![], vec![]);
    let mut calls = 0;
    for run in 0..7 {
        let order: [bool; 2] = if run % 2 == 0 { [true, false] } else { [false, true] };
        let mut got = vec![];
        for copy in order {
            let (took, n, last) = walk(data, op, seek, copy);
            if copy {
                old.push(took)
            } else {
                new.push(took)
            }
            calls = n;
            got.push((n, last));
        }
        assert!(got.first() == got.get(1), "{what}: the readers differ");
    }
    let ms = |d: &Duration| format!("{:.2}", d.as_secs_f64() * 1000.0);
    println!("{what}: {} bytes, {calls} calls", data.len());
    println!("  by copy, ms:  {}", old.iter().map(ms).collect::<Vec<_>>().join(" "));
    println!("  in place, ms: {}", new.iter().map(ms).collect::<Vec<_>>().join(" "));
    let (o, w) = (median(&old), median(&new));
    println!("  median: by copy {} ms, in place {} ms, {:.1}x", ms(&o), ms(&w), o.as_secs_f64() / w.as_secs_f64().max(1e-9));
}

/// Times `token` and `search` walking a string by what each call leaves, against the copying
/// reference readers, in one process: strings of 4 KiB, 64 KiB and 512 KiB, of numbers and names
/// for `token` and of 128-byte lines for `search`. Run it in release:
/// `cargo test --release -p vectorcraft-eps --lib tests_strings::string_walks_timed -- --ignored --nocapture`.
#[test]
#[ignore = "manual timing probe; wall-clock performance depends on machine load"]
fn string_walks_timed() {
    for kib in [4, 64, 512] {
        let size = kib * 1024;
        let mut words = Vec::with_capacity(size + 16);
        let mut i = 0u32;
        while words.len() < size {
            let w = if i.is_multiple_of(2) { format!("{} ", i.wrapping_mul(2_654_435_761) % 100_000) } else { format!("/n{i} ") };
            words.extend_from_slice(w.as_bytes());
            i += 1;
        }
        compare(&format!("token, {kib} KiB"), &words, Op::Token, None);
        let lines: Vec<u8> = (0..size / 128).flat_map(|i| format!("{:<127}\n", format!("line {i}")).into_bytes()).collect();
        compare(&format!("search, {kib} KiB"), &lines, Op::Search, Some(b"\n"));
    }
}
