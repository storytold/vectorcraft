//! PostScript writing primitives: numbers, strings, paths, the prolog's short operator names, and
//! the data encodings images and embedded data use (ASCII85, run-length, Flate).

use craft_geom::{BezPath, FillRule};

pub(crate) use craft_ps::write::{
    LineCap, LineJoin, ShadingKind, bytes, deflate, inflate, matrix, num, push_image_array_ref, push_inline_image, push_line_style, push_num,
    push_num_places, push_nums, push_reusable_image_ref, push_reusable_image_resource, push_shading, string, written,
};

/// The procedures the page uses, in `VCdict`.
pub(crate) const PROLOG: &str = "/VCdict 64 dict def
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

/// Append path `bp` using the short operators defined by our `VCdict` prolog.
pub(crate) fn push_path(s: &mut String, bp: &BezPath) {
    craft_ps::write::push_path(s, bp, craft_ps::write::PathOps::SHORT);
}

/// The fill operator for `rule`.
pub(crate) fn fill_op(rule: FillRule) -> &'static str {
    match rule {
        FillRule::NonZero => "f\n",
        FillRule::EvenOdd => "f*\n",
    }
}

/// The clip operator for `rule` (it also ends the path).
pub(crate) fn clip_op(rule: FillRule) -> &'static str {
    match rule {
        FillRule::NonZero => "W\n",
        FillRule::EvenOdd => "W*\n",
    }
}

/// Append path `bp` without painting it, as an open path that Document Setup › Don't Fill Open Paths
/// left with nothing to paint: PostScript only holds a path that something uses, so it is a clip
/// repeated, with nothing drawn in it. The importer reads that back as the path.
pub(crate) fn push_unpainted(s: &mut String, bp: &BezPath, rule: FillRule) {
    s.push_str("q\n");
    for _ in 0..2 {
        push_path(s, bp);
        s.push_str(clip_op(rule));
    }
    s.push_str("Q\n");
}

/// `bytes` in ASCII85 with its `~>` end, in lines of about [`LINE`] characters, none starting
/// with `%` (DSC readers would take it for a comment).
pub(crate) use craft_eps::ascii85::encode as ascii85;

/// Characters of ASCII85 after which [`push_ascii85_comments`] starts a new line.
const COMMENT_LINE: usize = 100;

/// Append `bytes` in ASCII85 with its `~>` end on comment lines, each starting with `%`. No line
/// breaks before a `_` (a `%_` line is content), and the end marker stays on one line (earlier
/// versions of the reader look for it before they join the lines).
pub(crate) fn push_ascii85_comments(s: &mut String, bytes: &[u8]) {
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
pub(crate) fn ascii85_decode(text: &str) -> Option<Vec<u8>> {
    ascii85_decode_within(text, MAX_ASCII85)
}

/// [`ascii85_decode`] of at most `max` bytes: `z` is four bytes for one, so the length of the
/// text doesn't bound what it becomes (#1715).
pub(crate) fn ascii85_decode_within(text: &str, max: usize) -> Option<Vec<u8>> {
    craft_eps::ascii85::decode(text.as_bytes(), max)
}

/// The first end (`~>`) of the ASCII85 data at the start of `data`: the range from its `~` to just
/// past its `>`. White space in ASCII85 data is ignored (PLRM 3rd ed., §3.13, `ASCII85Decode`), and
/// a writer that breaks lines may put some between the two characters. Data in comment lines ends
/// as `import::lex::ascii85_end` finds.
pub(crate) fn ascii85_end(data: &[u8]) -> Option<std::ops::Range<usize>> {
    memchr::memchr_iter(b'~', data).find_map(|at| {
        let rest = data.get(at + 1..)?;
        let blanks = rest.iter().take_while(|b| b.is_ascii_whitespace()).count();
        (rest.get(blanks) == Some(&b'>')).then_some(at..at + blanks + 2)
    })
}

/// Run-length encoding (PackBits: what PostScript's `RunLengthDecode` reads), shared with TIFF.
pub(crate) use vectorcraft_render::encode::tiff::packbits;

#[cfg(test)]
mod tests {
    use super::{ascii85, ascii85_decode, num, push_num_places};

    #[test]
    fn shared_writer_preserves_vcdict_path_and_operands() {
        let mut path = craft_geom::BezPath::new();
        path.move_to((1.0, 2.0));
        path.line_to((3.0, 4.0));
        path.close_path();
        let mut output = String::new();
        super::push_path(&mut output, &path);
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
