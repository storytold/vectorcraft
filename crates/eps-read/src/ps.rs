//! PostScript writing primitives: numbers, strings, paths, the prolog's short operator names, and
//! the data encodings images and embedded data use (ASCII85, run-length, Flate).

use craft_geom::{Affine, BezPath, FillRule, PathEl, Point};
use vectorcraft_doc::ink_names::NameLimit;

pub(crate) use craft_ps::write::{LineCap, LineJoin, push_line_style};
pub use craft_ps::write::{
    ShadingKind, bytes, deflate, inflate, matrix, num, push_image_array_ref, push_inline_image, push_num, push_nums, push_reusable_image_ref,
    push_reusable_image_resource, push_shading, string, written,
};

/// The procedures the page uses, in `VCdict`.
pub const PROLOG: &str = "/VCdict 64 dict def
VCdict begin
/bd {bind def} bind def
/m {moveto} bd /l {lineto} bd /c {curveto} bd /h {closepath} bd
/f {fill} bd /f* {eofill} bd /S {stroke} bd
/W {clip newpath} bd /W* {eoclip newpath} bd
/q {gsave} bd /Q {grestore} bd /cm {concat} bd
/g {setgray} bd /rg {setrgbcolor} bd /k {setcmykcolor} bd
/w {setlinewidth} bd /J {setlinecap} bd /j {setlinejoin} bd /M {setmiterlimit} bd /d {setdash} bd
/op {setoverprint} bd
end
";

/// The most characters of a line, without its line end (Document Structuring Conventions, version
/// 3.0, section 3).
pub const MAX_LINE: usize = 255;

/// The comment line `key` with `text` as its string, without the line end: `text` is cut between two
/// characters to a line of [`MAX_LINE`].
pub fn comment(key: &str, text: &str) -> String {
    let limit = NameLimit { bytes: usize::MAX, escaped: MAX_LINE.saturating_sub(key.len() + 2) };
    format!("{key}{}", string(limit.cut(text)))
}

/// The start of a line that continues the comment above it.
pub const MORE: &str = "%%+ ";

/// The most characters an escape in a PostScript string takes (`\351`).
const MAX_ESCAPE: usize = 4;

/// The fewest characters of a line that [`push_comment`] continues on the next one.
pub const FULL_LINE: usize = MAX_LINE + 1 - MAX_ESCAPE;

/// Append the comment `key` with `value`, whose characters are printable ASCII. A value past the end
/// of the line goes on in [`MORE`] lines (DSC 3.0, section 5.2), broken anywhere but in the escapes
/// of its strings, so that no line is past [`MAX_LINE`] and the lines together hold all of it.
pub fn push_comment(s: &mut String, key: &str, value: &str) {
    let (mut head, mut rest) = (key, value);
    loop {
        let room = MAX_LINE - head.len();
        let mut end = 0;
        while end < rest.len() {
            let step = match rest.as_bytes().get(end..end + 2) {
                Some([b'\\', b'0'..=b'7']) => MAX_ESCAPE,
                Some([b'\\', _]) => 2,
                _ => 1,
            };
            if end + step > room {
                break;
            }
            end += step;
        }
        let (line, more) = rest.split_at(end);
        s.push_str(head);
        s.push_str(line);
        s.push('\n');
        if more.is_empty() {
            return;
        }
        (head, rest) = (MORE, more);
    }
}

/// `program` with each line past [`MAX_LINE`] broken at spaces between its tokens. Strings and
/// comments are left whole, and so is a token past the limit. Every string of `program` ends on the
/// line it starts on.
pub fn fold_lines(program: String) -> String {
    if program.lines().all(|l| l.len() <= MAX_LINE) {
        return program;
    }
    let mut out = String::with_capacity(program.len());
    for line in program.split_inclusive('\n') {
        push_folded(&mut out, line);
    }
    out
}

/// Append `line`, with its line end, as [`fold_lines`] breaks it.
fn push_folded(out: &mut String, line: &str) {
    let text = line.strip_suffix('\n').unwrap_or(line);
    // Where the line being filled starts, and the last space it can end at.
    let (mut start, mut space) = (0, None);
    let (mut depth, mut escaped) = (0usize, false);
    if text.len() > MAX_LINE {
        // The end of the text ends its last token.
        for (at, b) in text.bytes().chain(*b" ").enumerate() {
            match b {
                _ if escaped => escaped = false,
                b'\\' if depth > 0 => escaped = true,
                b'(' => depth += 1,
                b')' => depth = depth.saturating_sub(1),
                b'%' if depth == 0 => break,
                b' ' if depth == 0 => {
                    if at - start > MAX_LINE
                        && let Some(end) = space
                    {
                        out.push_str(&line[start..end]);
                        out.push('\n');
                        start = end + 1;
                    }
                    space = Some(at);
                }
                _ => {}
            }
        }
    }
    out.push_str(&line[start..]);
}

/// Decimals numbers are written with where the art isn't enlarged, as [`num`] writes them.
pub const PLACES: u32 = 4;

/// Decimals of the numbers of art drawn `stretch` times its size: enough to place it on the page to
/// about a thousandth of a point.
pub fn places_at(stretch: f64) -> u32 {
    let more = (stretch / 10.0).log10().ceil();
    // Not a number for a stretch that isn't one.
    if more > 0.0 { PLACES + more.min(300.0) as u32 } else { PLACES }
}

/// Appends `text` as a string of an `.ai` text document: UTF-16 after a byte order mark, between
/// parentheses, with a backslash before each byte that would end the string or escape another.
pub fn push_utf16_string(out: &mut Vec<u8>, text: &str) {
    out.push(b'(');
    for byte in [0xfe, 0xff].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)) {
        if matches!(byte, b'(' | b')' | b'\\') {
            out.push(b'\\');
        }
        out.push(byte);
    }
    out.push(b')');
}

/// `v` with at most `places` decimals, past the nine that [`craft_ps::write::push_num_places`]
/// writes too: as many of them as an `f64` holds.
pub fn push_num_places(s: &mut String, v: f64, places: u32) {
    if places <= 9 || !v.is_finite() || v == 0.0 {
        return craft_ps::write::push_num_places(s, v, places);
    }
    let held = (15.0 - v.abs().log10().floor()).max(0.0);
    let places = f64::from(places).min(held) as usize;
    let digits = format!("{v:.places$}");
    let digits = if places > 0 { digits.trim_end_matches('0').trim_end_matches('.') } else { &digits };
    s.push_str(if digits == "-0" { "0" } else { digits });
}

/// `vs` as numbers of at most `places` decimals separated by spaces, then a space.
pub fn push_nums_places(s: &mut String, vs: &[f64], places: u32) {
    for v in vs {
        push_num_places(s, *v, places);
        s.push(' ');
    }
}

/// Append path `bp`, its numbers with at most `places` decimals, using the short operators defined
/// by our `VCdict` prolog.
pub fn push_path(s: &mut String, bp: &BezPath, places: u32) {
    if places == PLACES {
        return craft_ps::write::push_path(s, bp, craft_ps::write::PathOps::SHORT);
    }
    let (mut last, mut start) = (Point::ZERO, Point::ZERO);
    for el in bp.elements() {
        // PostScript has no quadratic curves: the cubic that draws the same one.
        let el = match *el {
            PathEl::QuadTo(a, p) => PathEl::CurveTo(last + (a - last) * (2.0 / 3.0), p + (a - p) * (2.0 / 3.0), p),
            el => el,
        };
        match el {
            PathEl::MoveTo(p) => {
                push_nums_places(s, &[p.x, p.y], places);
                s.push_str("m\n");
                start = p;
            }
            PathEl::LineTo(p) => {
                push_nums_places(s, &[p.x, p.y], places);
                s.push_str("l\n");
            }
            PathEl::CurveTo(a, b, p) => {
                push_nums_places(s, &[a.x, a.y, b.x, b.y, p.x, p.y], places);
                s.push_str("c\n");
            }
            PathEl::QuadTo(..) => {}
            PathEl::ClosePath => s.push_str("h\n"),
        }
        last = el.end_point().unwrap_or(start);
    }
}

/// Append the matrix operand of the placement `m` of a pattern's tile or of type, to nine decimals,
/// or to `places` where the art around it needs more: art drawn at a small scale keeps its size and
/// place. A scale or slant too small for nine keeps nine digits, unless it is what rounding left of
/// a turn. One without which the art would be flat is always kept.
pub fn push_placement(s: &mut String, m: Affine, places: u32) {
    let coeffs = m.as_coeffs();
    let largest = coeffs.iter().take(4).fold(0.0_f64, |most, v| most.max(v.abs()));
    let [a, b, c, d, ..] = coeffs.map(|v| v / largest);
    // Whether the area rests on the first and last coefficients, or on the two between them.
    let (straight, crossed) = ((a * d).abs() > 1e-9 * (b * c).abs(), (b * c).abs() > 1e-9 * (a * d).abs());
    s.push('[');
    for (i, v) in coeffs.into_iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        let needed = if matches!(i, 0 | 3) { straight } else { crossed };
        if i < 4 && v != 0.0 && v.is_finite() && v.abs() < 1e-4 && (needed || v.abs() > largest * 1e-14) {
            let places = (8.0 - v.abs().log10().floor()).min(300.0) as usize;
            let digits = format!("{v:.places$}");
            s.push_str(digits.trim_end_matches('0').trim_end_matches('.'));
        } else {
            push_num_places(s, v, places.max(9));
        }
    }
    s.push(']');
}

/// The fill operator for `rule`.
pub fn fill_op(rule: FillRule) -> &'static str {
    match rule {
        FillRule::NonZero => "f\n",
        FillRule::EvenOdd => "f*\n",
    }
}

/// The clip operator for `rule` (it also ends the path).
pub fn clip_op(rule: FillRule) -> &'static str {
    match rule {
        FillRule::NonZero => "W\n",
        FillRule::EvenOdd => "W*\n",
    }
}

/// Append path `bp` without painting it, as an open path that Document Setup › Don't Fill Open Paths
/// left with nothing to paint: PostScript only holds a path that something uses, so it is a clip
/// repeated, with nothing drawn in it. The importer reads that back as the path.
pub fn push_unpainted(s: &mut String, bp: &BezPath, rule: FillRule, places: u32) {
    s.push_str("q\n");
    for _ in 0..2 {
        push_path(s, bp, places);
        s.push_str(clip_op(rule));
    }
    s.push_str("Q\n");
}

/// `bytes` in ASCII85 with its `~>` end, in lines of about [`LINE`] characters, none starting
/// with `%` (DSC readers would take it for a comment).
pub use craft_eps::ascii85::encode as ascii85;

/// Characters of ASCII85 after which [`push_ascii85_comments`] starts a new line.
const COMMENT_LINE: usize = 100;

/// Append `bytes` in ASCII85 with its `~>` end on comment lines, each starting with `%`. No line
/// breaks before a `_` (a `%_` line is content), and the end marker stays on one line (earlier
/// versions of the reader look for it before they join the lines).
pub fn push_ascii85_comments(s: &mut String, bytes: &[u8]) {
    let mut col = 0;
    s.push('%');
    for ch in ascii85(bytes).chars().filter(|c| !c.is_whitespace()) {
        if col >= COMMENT_LINE && ch != '_' && !(ch == '>' && s.ends_with('~')) {
            s.push_str("\n%");
            col = 0;
        }
        s.push(ch);
        col += 1;
    }
    s.push('\n');
}

/// Most bytes [`ascii85_decode`] makes: what one filter or data section may hold.
pub(crate) const MAX_ASCII85: usize = 1 << 28;

/// ASCII85 `text` (whitespace ignored, up to `~>`) decoded; `None` when it is malformed or longer
/// than [`MAX_ASCII85`].
pub fn ascii85_decode(text: &str) -> Option<Vec<u8>> {
    ascii85_decode_within(text, MAX_ASCII85)
}

/// [`ascii85_decode`] of at most `max` bytes: `z` is four bytes for one, so the length of the
/// text doesn't bound what it becomes (#1715).
pub fn ascii85_decode_within(text: &str, max: usize) -> Option<Vec<u8>> {
    craft_eps::ascii85::decode(text.as_bytes(), max)
}

/// The first end (`~>`) of the ASCII85 data at the start of `data`: the range from its `~` to just
/// past its `>`. White space in ASCII85 data is ignored (PLRM 3rd ed., §3.13, `ASCII85Decode`), and
/// a writer that breaks lines may put some between the two characters. Data in comment lines ends
/// as `import::lex::ascii85_end` finds.
pub fn ascii85_end(data: &[u8]) -> Option<std::ops::Range<usize>> {
    memchr::memchr_iter(b'~', data).find_map(|at| {
        let rest = data.get(at + 1..)?;
        let blanks = rest.iter().take_while(|b| b.is_ascii_whitespace()).count();
        (rest.get(blanks) == Some(&b'>')).then_some(at..at + blanks + 2)
    })
}

/// Run-length encoding (PackBits: what PostScript's `RunLengthDecode` reads), shared with TIFF.
pub use vectorcraft_render::encode::tiff::packbits;

#[cfg(test)]
mod tests {
    use super::{ascii85, ascii85_decode, fold_lines, num, push_comment, push_num_places, push_utf16_string};

    #[test]
    fn long_program_lines_break_between_tokens() {
        // 251 characters, a space and 3 more fill a line.
        let full = format!("{} def", "a".repeat(251));
        assert_eq!(fold_lines(format!("q\n{full}\nQ\n")), format!("q\n{full}\nQ\n"));
        assert_eq!(fold_lines(format!("{full} Q\nq")), format!("{full}\nQ\nq"));
        assert_eq!(fold_lines(format!("b c {full} d")), format!("b c {}\ndef d", "a".repeat(251)));
        // The spaces of a string, one with escaped and nested parentheses included, stay.
        let string = format!(r"(\({}\\ (in a string) )", "b ".repeat(100));
        assert_eq!(fold_lines(format!("{string} cvn {string} cvn {string}\n")), format!("{string} cvn\n{string} cvn\n{string}\n"));
        // A token past the limit is alone on its line, and a comment is whole.
        let long = "c".repeat(300);
        assert_eq!(fold_lines(format!("1 {long} 2 3\n")), format!("1\n{long}\n2 3\n"));
        let comment = format!("%%Title: ({})\n", "d ".repeat(200));
        assert_eq!(fold_lines(comment.clone()), comment);
    }

    /// A byte of a UTF-16 unit that would end the string or escape another is escaped: U+2829 and U+5C28 hold three.
    #[test]
    fn utf16_strings_escape_the_bytes_that_end_them() {
        let mut out = Vec::new();
        push_utf16_string(&mut out, "\u{2829}\u{5C28}A");
        assert_eq!(out, b"(\xfe\xff\\(\\)\\\\\\(\0A)");
    }

    #[test]
    fn long_comments_go_on_between_the_escapes_of_their_strings() {
        let written = |value: &str| {
            let mut s = String::new();
            push_comment(&mut s, "%%For: ", value);
            s
        };
        let fits = "e".repeat(248);
        assert_eq!(written(&fits), format!("%%For: {fits}\n"));
        assert_eq!(written(&format!("{fits}fg")), format!("%%For: {fits}\n%%+ fg\n"));
        for (escape, before) in [(r"\351", 245), (r"\\", 247), (r"\(", 247)] {
            let start = "e".repeat(before);
            assert_eq!(written(&format!("{start}{escape}351")), format!("%%For: {start}\n%%+ {escape}351\n"), "{escape}");
        }
        // The lines after the first hold 251 characters each.
        assert_eq!(written(&"h".repeat(248 + 251 + 1)), format!("%%For: {}\n%%+ {}\n%%+ h\n", "h".repeat(248), "h".repeat(251)));
    }

    #[test]
    fn shared_writer_preserves_vcdict_path_and_operands() {
        let mut path = craft_geom::BezPath::new();
        path.move_to((1.0, 2.0));
        path.line_to((3.0, 4.0));
        path.close_path();
        let mut output = String::new();
        super::push_path(&mut output, &path, super::PLACES);
        assert_eq!(output, "1 2 m\n3 4 l\nh\n");
        assert_eq!(super::matrix(craft_geom::Affine::IDENTITY), "[1 0 0 1 0 0]");
        assert_eq!(super::fill_op(craft_geom::FillRule::EvenOdd), "f*\n");
        assert_eq!(super::clip_op(craft_geom::FillRule::NonZero), "W\n");
    }

    #[test]
    fn shared_writer_keeps_large_integer_zeroes_and_bounded_flate() {
        let mut output = String::new();
        push_num_places(&mut output, 1e15, 0);
        assert_eq!(output, "1000000000000000");
        let packed = super::deflate(b"EPS payload");
        assert_eq!(super::inflate(&packed, 11).as_deref(), Some(&b"EPS payload"[..]));
        assert!(super::inflate(&packed, 10).is_none());
        assert_eq!(super::inflate(&packed, u64::MAX).as_deref(), Some(&b"EPS payload"[..]));
        assert!(super::inflate(&packed[..packed.len() - 1], 11).is_none());
    }

    #[test]
    fn ascii85_first_line_never_starts_with_percent() {
        let data = [0x0C, 0x80, 0, 0, 1, 2, 3, 4];
        let s = ascii85(&data);
        assert!(s.lines().all(|l| !l.starts_with('%')), "got {s:?}");
        assert_eq!(ascii85_decode(&s).as_deref(), Some(&data[..]));
    }

    /// Where a line is full, a `_` and the `>` of the end marker stay on it.
    #[test]
    fn ascii85_comment_lines_do_not_start_with_an_underscore_or_split_the_end() {
        // Five characters for each four bytes: the 21st group starts a line, with `_`.
        let mut underscore = [1, 2, 3, 4].repeat(20);
        underscore.extend([0xC2, 0, 0, 0]);
        // 99 characters, so that the `~` is a line's last.
        let end = [1, 2, 3, 4].repeat(20)[..79].to_vec();
        for (data, kept) in [(underscore, '_'), (end, '>')] {
            let mut s = String::new();
            super::push_ascii85_comments(&mut s, &data);
            assert_eq!(s.lines().next().and_then(|l| l.chars().last()), Some(kept), "{s}");
            assert!(s.ends_with("~>\n") && s.lines().all(|l| l.starts_with('%') && !l.starts_with("%_")), "{s}");
            let joined: String = s.lines().map(|l| &l[1..]).collect();
            assert_eq!(ascii85_decode(&joined).as_deref(), Some(&data[..]));
        }
    }

    #[test]
    fn huge_finite_numbers_are_valid_postscript() {
        for v in [1.5e305, -1.5e305, f64::MAX, f64::MIN] {
            let s = num(v);
            assert!(!s.is_empty(), "{v}");
            assert!(s.chars().all(|c| c.is_ascii_digit() || c == '-' || c == '.'), "{v}: got {s:?}");
        }
    }

    #[test]
    fn numbers_keep_the_decimals_asked_for() {
        let places = |v: f64, n: u32| {
            let mut s = String::new();
            push_num_places(&mut s, v, n);
            s
        };
        assert_eq!(num(0.123_456_78), "0.1235");
        assert_eq!(places(0.123_456_78, 7), "0.1234568");
        assert_eq!(places(f64::from(0.4f32), 7), "0.4");
        assert_eq!(places(2.5, 7), "2.5");
        assert_eq!(places(f64::NAN, 7), "0");
        // Past nine decimals, the digits an `f64` holds and no others.
        for (v, n, text) in [(5e-11, 15, "0.00000000005"), (-1e-20, 15, "0"), (12.5, 15, "12.5"), (0.1, 30, "0.1"), (0.3, 30, "0.3")] {
            assert_eq!(places(v, n), text, "{v} to {n} decimals");
        }
        assert_eq!(places(1e17, 12), "100000000000000000");
        assert_eq!(places(f64::NAN, 12), "0");
    }

    /// Art that is drawn enlarged is written with the decimals that place it on the page.
    #[test]
    fn enlarged_art_is_written_with_more_decimals() {
        for (stretch, places) in [(0.0, 4), (1.0, 4), (10.0, 4), (11.0, 5), (1e5, 8), (1e6, 9), (4e11, 15), (f64::INFINITY, 304), (f64::NAN, 4)] {
            assert_eq!(super::places_at(stretch), places, "{stretch}");
        }
        let mut path = craft_geom::BezPath::new();
        path.move_to((0.123_456_78, 0.0));
        path.quad_to((3.0, 3.0), (6.0, 0.0));
        path.close_path();
        path.line_to((1.0, 1.0));
        let written = |places: u32| {
            let mut s = String::new();
            super::push_path(&mut s, &path, places);
            s
        };
        assert_eq!(written(8), "0.12345678 0 m\n2.04115226 2 4 2 6 0 c\nh\n1 1 l\n");
        assert_eq!(written(4), "0.1235 0 m\n2.0412 2 4 2 6 0 c\nh\n1 1 l\n");
    }

    /// A placement keeps nine digits of a tiny scale or slant, and drops what is left of a turn.
    #[test]
    fn a_placement_keeps_tiny_scales() {
        let written = |coeffs: [f64; 6]| {
            let mut s = String::new();
            super::push_placement(&mut s, craft_geom::Affine::new(coeffs), super::PLACES);
            s
        };
        // In an enlarged tile its place keeps as many decimals as the art there.
        let mut nested = String::new();
        super::push_placement(&mut nested, craft_geom::Affine::translate((3e-11, 8e-11)), 15);
        assert_eq!(nested, "[1 0 0 1 0.00000000003 0.00000000008]");
        assert_eq!(written([1e-10, 0.0, 0.0, 1000.0, 5.0, 0.123_456_789_123]), "[0.0000000001 0 0 1000 5 0.123456789]");
        assert_eq!(written([-1.234_567_891_2e-7, 0.0, 2.5e-5, 3.0, 0.0, 0.0]), "[-0.000000123456789 0 0.000025 3 0 0]");
        assert_eq!(written([6e-17, 1.0, -1.0, 6e-17, 0.0, 0.0]), "[0 1 -1 0 0 0]");
        assert_eq!(written([4.0, 0.0, 0.0, 4.0, 0.0, 1e-10]), "[4 0 0 4 0 0]");
        // A tile far wider than it is tall, placed upright, turned and slanted.
        assert_eq!(written([1e-10, 0.0, 0.0, 1e5, 0.0, 0.0]), "[0.0000000001 0 0 100000 0 0]");
        assert_eq!(written([6e-12, 1e5, -1e-10, 6e-27, 0.0, 0.0]), "[0 100000 -0.0000000001 0 0 0]");
        assert_eq!(written([1e-10, 1e5, 0.0, 1e5, 0.0, 0.0]), "[0.0000000001 100000 0 100000 0 0]");
    }

    #[test]
    fn shared_scene_syntax_preserves_vc_names_and_shading() {
        let mut line = String::new();
        super::push_line_style(&mut line, 3.0, super::LineCap::Square, super::LineJoin::Round, 4.0, Some((&[5.0, 1.5], 0.5)));
        assert_eq!(line, "3 w 2 J 1 j 4 M [5 1.5] 0.5 d\n");

        let mut shading = String::new();
        super::push_shading(
            &mut shading,
            super::ShadingKind::Axial,
            "/DeviceCMYK",
            &[0.0, 0.0, 100.0, 0.0],
            4,
            &[(0.0, vec![0.0, 1.0, 1.0, 0.0]), (1.0, vec![1.0, 0.0, 1.0, 0.0])],
        );
        assert!(shading.contains("/ShadingType 2 /ColorSpace /DeviceCMYK"));
        assert!(shading.ends_with(">> shfill\n"));

        let mut inline = String::new();
        super::push_inline_image(&mut inline, "VCsrc", "", "<< /ImageType 1", "/FlateDecode", "image", "~>\n");
        assert_eq!(
            inline,
            "{ /VCsrc currentfile /ASCII85Decode filter def\n<< /ImageType 1\n/DataSource VCsrc /FlateDecode filter >> image\nVCsrc flushfile } exec\n~>\n"
        );
    }
}
