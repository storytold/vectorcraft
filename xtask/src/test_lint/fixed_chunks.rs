//! The `fixed-chunks` rule: `chunks_exact(4)` and `chunks_exact_mut(4)`, which Clippy's
//! `chunks_exact_to_as_chunks` refuses.
//!
//! `bytes.as_chunks::<4>().0` gives the same chunks as arrays of 4 bytes, so an index in one is checked when
//! the code compiles. The rule reports a size that is a number or a constant that the file declares, when the
//! call is in the block of the constant. It does not report a size that the code works out, a constant of
//! another file, `rchunks_exact`, or code that no build has (`#[cfg(any())]`).

use super::flow::arguments;
use super::shared_process::type_head;
use super::{File, Hit, Rule, enclosing_open, matching, norm, skip_ws, words};

/// The methods, each with the one to use.
const METHODS: [(&str, &str); 2] = [("chunks_exact", "as_chunks"), ("chunks_exact_mut", "as_chunks_mut")];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    let mut hits = vec![];
    for (method, instead) in METHODS {
        for at in words(m, method.as_bytes(), 0, m.len()) {
            let args = arguments(m, at);
            let [(from, to)] = args[..] else { continue };
            let size = norm(&m[from..to]);
            if m[..at].trim_ascii_end().ends_with(b".") && (is_number(&size) || is_constant(m, &size, at)) && !file.is_never_built(at) {
                let note = format!("`{method}({size})` has a fixed size: `{instead}::<{size}>().0` gives arrays");
                hits.push(file.hit(at, Rule::FixedChunks, file.test_at(at), note));
            }
        }
    }
    hits
}

fn is_number(size: &str) -> bool {
    size.starts_with(|c: char| c.is_ascii_digit()) && size.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Whether the file declares a constant of the name `size` that the code at `at` can use. A `const` parameter is
/// none, and the constant of an `impl` or a trait has no name without its type.
fn is_constant(m: &[u8], size: &str, at: usize) -> bool {
    words(m, b"const", 0, m.len()).into_iter().any(|keyword| {
        let name = skip_ws(m, keyword + "const".len());
        let is_parameter = matches!(m[..keyword].trim_ascii_end().last(), Some(b'<' | b','));
        let is_named = m[name..].strip_prefix(size.as_bytes()).is_some_and(|rest| !size.is_empty() && rest.trim_ascii_start().starts_with(b":"));
        let reaches = || enclosing_open(m, keyword).is_none_or(|open| open < at && matching(m, open).is_some_and(|close| at < close));
        !is_parameter && is_named && reaches() && type_head(m, keyword).is_none()
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::Hit;

    fn hits_in(src: &str) -> Vec<Hit> {
        lint_file("crates/x/src/pixels.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "fixed-chunks").collect()
    }

    #[test]
    fn a_fixed_size_is_reported_in_all_code() {
        for (call, note) in [
            ("bytes.chunks_exact(4)", "`chunks_exact(4)` has a fixed size: `as_chunks::<4>().0` gives arrays"),
            (
                "bytes\n        .chunks_exact_mut( 2_usize )",
                "`chunks_exact_mut(2_usize)` has a fixed size: `as_chunks_mut::<2_usize>().0` gives arrays",
            ),
            ("bytes.chunks_exact(SIZE)", "`chunks_exact(SIZE)` has a fixed size: `as_chunks::<SIZE>().0` gives arrays"),
        ] {
            let src = format!("const SIZE: usize = 4;\nfn read(bytes: &mut [u8]) {{\n    let chunks = {call};\n}}\n");
            assert_eq!(hits_in(&src).iter().map(|h| h.note.as_str()).collect::<Vec<_>>(), [note], "{call}");
            assert_eq!(hits_in(&format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")).len(), 1, "{call}");
        }
    }

    #[test]
    fn another_size_or_method_is_not_reported() {
        for call in [
            "bytes.chunks_exact(width)",
            "bytes.chunks_exact(4 * width)",
            "bytes.chunks_exact(self.0)",
            "bytes.chunks_exact(OTHER)",
            "bytes.chunks_exact(N)",
            "bytes.chunks(4)",
            "bytes.rchunks_exact(4)",
            "chunks_exact(4)",
            "\"bytes.chunks_exact(4)\"",
        ] {
            let src = format!("fn read<const N: usize>(bytes: &[u8]) {{\n    let chunks = {call};\n}}\n");
            assert_eq!(hits_in(&src), [], "{call}");
        }
    }

    #[test]
    fn a_constant_counts_in_its_own_block() {
        let src = "fn first(bytes: &[u8]) {\n    const SIZE: usize = 4;\n    if ready() {\n        bytes.chunks_exact(SIZE);\n    }\n}\nfn second(bytes: &[u8], SIZE: usize) {\n    bytes.chunks_exact(SIZE);\n}\n";
        assert_eq!(hits_in(src).iter().map(|h| h.line).collect::<Vec<_>>(), [4]);
        let inside = src.replace("    const SIZE: usize = 4;\n", "").replace(", SIZE: usize", "");
        let everywhere = format!("const SIZE: usize = 4;\n{inside}");
        assert_eq!(hits_in(&everywhere).iter().map(|h| h.line).collect::<Vec<_>>(), [4, 8]);
    }

    #[test]
    fn a_constant_of_a_type_is_not_a_parameter_of_its_name() {
        let src = "struct S;\nimpl S {\n    const WIDTH: usize = 4;\n    fn read(bytes: &[u8], WIDTH: usize) {\n        bytes.chunks_exact(WIDTH);\n    }\n}\n";
        assert_eq!(hits_in(src), []);
        let of_file = src.replace(", WIDTH: usize", "").replace("struct S;", "const WIDTH: usize = 4;");
        assert_eq!(hits_in(&of_file).iter().map(|h| h.line).collect::<Vec<_>>(), [5]);
    }

    #[test]
    fn code_that_no_build_has_is_not_reported() {
        let src = "fn read(bytes: &[u8]) {\n    bytes.chunks_exact(4);\n}\n";
        for (gate, count) in [("any()", 0), ("all(windows, any())", 0), ("windows", 1), ("any(windows)", 1), ("not(any())", 1)] {
            assert_eq!(hits_in(&format!("#[cfg({gate})]\n{src}")).len(), count, "{gate}");
        }
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let src = "fn read(bytes: &[u8]) {\n    let chunks = bytes.chunks_exact(4);\n}\n";
        let failed = finish(&hits_in(src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("fixed-chunks: take the chunks as arrays"), "{failed}");
        let allowed = src.replace("    let", "    // test-lint: allow fixed-chunks the type is no slice\n    let");
        assert_ne!(allowed, src);
        assert_eq!(hits_in(&allowed), []);
    }
}
