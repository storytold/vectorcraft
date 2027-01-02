//! Which fields a command's params doc says a call must give. `cargo xtask icons` compiles this file
//! too, so it uses the standard library alone.

/// Does a params doc name a field a call must give? Its fields are the top-level parts of its
/// first `{…}`. A field is optional when it is empty, starts with `…`, gives a default (`rows=10`)
/// or each of its names ends with `?` (`id?|ids?: [id…]`); `{index | indices}` names a required
/// field. A part whose names have spaces goes on describing the field before it, as `both or neither` in
/// `{first?, last?: numbers of lines, both or neither}`. A doc that does not start with `{` names none.
pub(super) fn names_a_required_field(params: &str) -> bool {
    let required = |f: &str| {
        let f = f.trim();
        let end = f.find([':', '=', '(']).unwrap_or(f.len());
        let must_give = |name: &str| !name.is_empty() && !name.ends_with('?') && !name.contains(char::is_whitespace);
        !f.starts_with('…') && !f[end..].starts_with('=') && f[..end].split('|').any(|name| must_give(name.trim()))
    };
    let Some(rest) = params.strip_prefix('{') else { return false };
    let mut start = 0;
    for (i, ch, depth) in outside_marks(rest, &['"']) {
        match ch {
            '}' if depth == 0 => return required(&rest[start..i]),
            ',' if depth == 0 => {
                if required(&rest[start..i]) {
                    return true;
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    false
}

/// Each character of `text` that is not one of `marks` or inside a span a mark opens and the same
/// mark closes, with its byte offset and the number of `{`, `[` and `(` groups open before it. A
/// closing `}`, `]` or `)` comes with a count that includes the group it closes, and one with no
/// group open counts none.
pub(super) fn outside_marks<'a>(text: &'a str, marks: &'static [char]) -> impl Iterator<Item = (usize, char, usize)> + 'a {
    let (mut depth, mut quote) = (0usize, None::<char>);
    text.char_indices().filter_map(move |(i, ch)| {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            return None;
        }
        if marks.contains(&ch) {
            quote = Some(ch);
            return None;
        }
        let before = depth;
        match ch {
            '{' | '[' | '(' => depth += 1,
            '}' | ']' | ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        Some((i, ch, before))
    })
}
