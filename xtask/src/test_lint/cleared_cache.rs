//! The `cleared-cache` rule: a cache of textures that is emptied when it is full.
//!
//! `if cache.len() > 256 { cache.clear(); }` before an `insert` drops every texture, also those that this
//! frame has drawn already. A window that shows more pictures than the limit makes all of them again on
//! each frame, and a texture that is freed before the frame is painted shows nothing.
//!
//! In code that ships, the rule reports `list.clear()` anywhere in the then block of an `if` that tests
//! whether `list.len()` exceeds, reaches, or equals a limit. Equality with a literal zero is left out.
//! Another condition beside that test makes no difference: `len >= MAX || stale` and the same condition
//! written as `!(len < MAX && !stale)` both empty a list that is full.
//! The rule checks the declared types of the list and the values added to it. It looks for
//! `TextureHandle` or a name that starts or ends with `Texture`, excluding known metadata types.
//! It also recognizes added values that keep the result of `load_texture`. It misses limits checked
//! in another function, maps replaced with new ones, and textures added through `entry`.

use super::double_borrow::has_left;
use super::flow::{Callable, Source, Span, arguments, binding, callables, receiver, source, type_name};
use super::loops::{constant, is_word, shipped};
use super::name_scan::GROWS;
use super::shared_process::type_head;
use super::{
    File, Hit, Rule, angle_end, boolean_operands, calls_at, conditional_body, contains, enclosing_open, integer_literal, is_ident, matching, norm,
    skip_turbofish, skip_ws, split_args, unparenthesized, words,
};

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b"clear") || !contains(&file.m, b"exture") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let functions = callables(m);
    let calls: Vec<(usize, String)> = calls_at(m, 0, m.len()).into_iter().filter(|(_, _, method)| *method).map(|(at, name, _)| (at, name)).collect();
    let list_of = |at: usize| {
        let (from, to) = receiver(m, at);
        (from, unlocked(&m[from..to]))
    };
    // Whether the function `own` adds a texture to `list`.
    let takes_textures = |own: &Callable, list: &str| {
        let is_texture = |(name, at): (String, usize)| {
            declares_textures(m, &functions, own, &name, at)
                || matches!(source(m, &functions, &name, at), Some(Source::Let(value)) if loads_texture(m, value))
        };
        let grows = calls.iter().filter(|(at, name)| own.span.0 < *at && *at < own.span.1 && GROWS.contains(&name.as_str()));
        let added = grows.filter(|(at, _)| list_of(*at).1 == list).flat_map(|(at, _)| arguments(m, *at));
        added.into_iter().any(|value| names_in(m, value).into_iter().any(is_texture) || loads_texture(m, value))
    };
    calls
        .iter()
        .filter(|(_, name)| name == "clear")
        .filter_map(|&(at, _)| {
            let (from, list) = list_of(at);
            let holders = functions.iter().filter(|f| f.scope.is_none() && f.body.0 < at && at < f.body.1);
            let own = holders.max_by_key(|f| f.body.0)?;
            let limit = limit_of(m, from, &list, own.body.0)?;
            (takes_textures(own, &list) || declares_textures(m, &functions, own, &list, at)).then(|| {
                let note = format!("empties `{list}`, which holds textures, when it is full");
                Hit { column: file.lines.column(at), first: file.lines.of(limit), ..file.hit(at, Rule::ClearedCache, "", note) }
            })
        })
        .collect()
}

/// The values in `from..to` that are passed whole or as a clone, with where they are: `tries` and `tex` of
/// `(tries, tex.clone())`, but not the `tex` of `tex.id()`.
fn names_in(m: &[u8], (from, to): Span) -> Vec<(String, usize)> {
    let starts = (from..to).filter(|&at| is_ident(m[at]) && (at == from || !is_ident(m[at - 1]) && m[at - 1] != b'.'));
    let names = starts.map(|at| (m[at..to].iter().take_while(|&&c| is_ident(c)).map(|&c| char::from(c)).collect::<String>(), at));
    names.filter(|(name, at)| is_passed_on(m, at + name.len(), to)).collect()
}

/// Whether the value that ends at `end` is passed whole or as a clone in the expression up to `to`, also out of
/// parentheses around it: `(tex).clone()`, but not `(tex).id()` or `tex.clone().id()`.
fn is_passed_on(m: &[u8], mut end: usize, to: usize) -> bool {
    loop {
        let next = skip_ws(m, end);
        if next >= to {
            return true;
        }
        if m[next] == b'.' {
            let name = skip_ws(m, next + 1);
            let open = skip_ws(m, name + "clone".len());
            match matching(m, open).filter(|_| is_word(m, name, b"clone") && m[open] == b'(') {
                Some(close) => end = close + 1,
                None => return false,
            }
        } else if m[next] == b')' && enclosing_open(m, next).is_some_and(|open| is_group(m, open, next)) {
            end = next + 1;
        } else {
            return true;
        }
    }
}

/// Whether the parentheses only group the expression in them: they are no arguments and no tuple.
fn is_group(m: &[u8], open: usize, close: usize) -> bool {
    !has_left(m, open)
        && !m[..open].trim_ascii_end().ends_with(b"!")
        && split_args(m, open + 1, close).len() == 1
        && !m[..close].trim_ascii_end().ends_with(b",")
}

/// Whether a value in `from..to` is a texture that is loaded there: not the `id()` of one.
fn loads_texture(m: &[u8], (from, to): Span) -> bool {
    words(m, b"load_texture", from, to).into_iter().any(|at| {
        let open = skip_turbofish(m, skip_ws(m, at + "load_texture".len()));
        m.get(open) == Some(&b'(') && matching(m, open).is_some_and(|close| close < to && is_passed_on(m, close + 1, to))
    })
}

/// The code without its whitespace and the borrows of its cells: `self.tiles` of `self.tiles.borrow_mut()`.
fn unlocked(code: &[u8]) -> String {
    norm(code).replace(".borrow_mut()", "").replace(".borrow()", "")
}

/// The `if` that compares the length of `list` with a limit and has the statement at `at` in its block.
fn limit_of(m: &[u8], at: usize, list: &str, body: usize) -> Option<usize> {
    if list.is_empty() {
        return None;
    }
    let length = format!("{list}.len()");
    let opens = std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open));
    opens.take_while(|&open| open > body).filter(|&open| m[open] == b'{').find_map(|open| {
        let parent = enclosing_open(m, open)?;
        let start = words(m, b"if", parent + 1, open).into_iter().rfind(|&at| enclosing_open(m, at) == Some(parent) && !m[..at].ends_with(b"r#"))?;
        let head = start + "if".len();
        if conditional_body(m, head) != Some(open) {
            return None;
        }
        let condition = unlocked(&m[head..open]);
        let mut terms = vec![];
        limit_terms(&condition, true, &mut terms);
        let is_limit = |&(positive, term): &(bool, &str)| passes_limit(term, positive, &length) || equals_limit(term, positive, &length);
        terms.iter().any(is_limit).then_some(start)
    })
}

/// The operands of `condition` ([`boolean_operands`]), each with whether it has to hold. A block gives the operands
/// of its result, and its statements as one more text.
fn limit_terms<'a>(condition: &'a str, positive: bool, out: &mut Vec<(bool, &'a str)>) {
    let mut operands = vec![];
    boolean_operands(condition, positive, 0, &mut operands);
    for (positive, _, term) in operands {
        match block_parts(term) {
            Some((statements, result)) => {
                out.push((true, statements));
                limit_terms(result, positive, out);
            }
            None => out.push((positive, term)),
        }
    }
}

/// The statements and the result of a `term` that is a block: `record();` and `c.len()==MAX` of
/// `{record();c.len()==MAX}`.
fn block_parts(term: &str) -> Option<(&str, &str)> {
    let inner = term.strip_prefix('{')?.strip_suffix('}').filter(|_| matching(term.as_bytes(), 0) == Some(term.len() - 1))?;
    let code = inner.as_bytes();
    let (mut at, mut result) = (0, 0);
    while at < code.len() {
        let next = matching(code, at).map_or(at + 1, |close| close + 1);
        let rest = &code[next..];
        // A statement can end with a block: `if a { b(); } c.len() == MAX`.
        let after_block =
            code[at] == b'{' && rest.first().is_some_and(|&c| is_ident(c)) && !rest.starts_with(b"else{") && !rest.starts_with(b"elseif");
        if code[at] == b';' || after_block {
            result = next;
        }
        at = next;
    }
    Some(inner.split_at(result))
}

/// Whether `term` compares `length` with a limit that it is over or has reached. A term that is not `positive` has to
/// be false: `c.len() < MAX` of `!(c.len() < MAX)`.
fn passes_limit(term: &str, positive: bool, length: &str) -> bool {
    term.match_indices(length).any(|(at, _)| {
        let (mut before, mut after) = (&term[..at], &term[at + length.len()..]);
        while let (Some(left), Some(right)) = (before.strip_suffix('('), after.strip_prefix(')')) {
            if left.bytes().last().is_some_and(|c| is_ident(c) || matches!(c, b')' | b']')) {
                break;
            }
            (before, after) = (left, right);
        }
        // `other.tiles.len()` is the length of another list.
        let whole = !before.bytes().last().is_some_and(|c| is_ident(c) || matches!(c, b'.' | b'!'));
        // What a function makes of a comparison is not its opposite: `!is_low(c.len() < MAX)`.
        let whole = whole && (positive || enclosing_open(term.as_bytes(), before.len()).is_none());
        let (over, under) = if positive { ('>', '<') } else { ('<', '>') };
        // Two of one sign are a shift.
        let greater = after.strip_prefix(over).is_some_and(|rest| !rest.starts_with(over));
        let left = before.strip_suffix('=').unwrap_or(before);
        let less = left.strip_suffix(under).is_some_and(|rest| !rest.ends_with(under));
        whole && (greater || less) && !before.match_indices("!(").any(|(not, _)| matching(term.as_bytes(), not + 1).is_some_and(|close| at < close))
    })
}

/// Whether `term` compares `length` for equality with a limit other than a literal zero. A term that is not `positive`
/// has to be false: `c.len() != MAX` of `!(c.len() != MAX)`.
fn equals_limit(term: &str, positive: bool, length: &str) -> bool {
    let Some((left, right)) = term.split_once(if positive { "==" } else { "!=" }) else { return false };
    let (left, right) = (unparenthesized(left), unparenthesized(right));
    (left == length && integer_literal(right) != Some(0)) || (right == length && integer_literal(left) != Some(0))
}

/// Whether `list`, which the function `own` uses at `at`, is declared with a type that names a texture: a field of the
/// function's own type (`self.tiles`), a local or a parameter, or a `static` of the file. `functions` are the
/// [`callables`] of the file.
fn declares_textures(m: &[u8], functions: &[Callable], own: &Callable, list: &str, at: usize) -> bool {
    let field = list.strip_prefix("self.");
    let name = field.unwrap_or(list);
    if name.is_empty() || !name.bytes().all(is_ident) {
        return false;
    }
    let kind_at = |decl: usize| {
        let kind = skip_ws(m, decl + name.len());
        let typed = m.get(kind) == Some(&b':') && m.get(kind + 1) != Some(&b':');
        typed.then(|| (kind + 1, kind_end(m, kind + 1)))
    };
    let last_typed = |(from, to): Span| words(m, name.as_bytes(), from, to).into_iter().rev().find_map(kind_at);
    let kind = if field.is_some() {
        fields_of(m, own).and_then(last_typed)
    } else if constant(list) {
        last_typed((0, m.len()))
    } else {
        // Only the binding that the code at `at` sees counts, also when it has no type.
        binding(m, functions, name, at).and_then(|(bound, _)| match functions.iter().find(|f| f.body.0 == bound) {
            Some(function) => last_typed((function.span.0, bound)),
            None => words(m, name.as_bytes(), bound, at).first().and_then(|&decl| kind_at(decl)),
        })
    };
    kind.is_some_and(|(from, to)| {
        m[from..to].split(|&c| !is_ident(c)).any(|name| match name {
            b"SizedTexture" | b"TextureId" | b"TextureOptions" | b"TextureFilter" | b"TextureWrapMode" | b"TextureMeta" | b"TextureFormat"
            | b"TextureDescriptor" => false,
            b"TextureHandle" => true,
            _ => name.starts_with(b"Texture") || name.ends_with(b"Texture"),
        })
    })
}

/// The braces of the struct that the method `own` belongs to.
fn fields_of(m: &[u8], own: &Callable) -> Option<Span> {
    let kind = type_name(m, type_head(m, own.span.0)?);
    words(m, b"struct", 0, m.len()).into_iter().find_map(|at| {
        let name = skip_ws(m, at + "struct".len());
        if !is_word(m, name, kind.as_bytes()) {
            return None;
        }
        let open = name + m[name..].iter().position(|c| matches!(c, b'{' | b';'))?;
        Some((open, matching(m, open)?))
    })
}

/// Where the type that starts at `at` ends.
fn kind_end(m: &[u8], mut at: usize) -> usize {
    while at < m.len() {
        at = match m[at] {
            b'<' => angle_end(m, at),
            b'(' | b'[' => matching(m, at).map_or(m.len(), |close| close + 1),
            b',' | b';' | b'=' | b'{' | b'}' | b')' | b'|' => return at,
            _ => at + 1,
        };
    }
    m.len()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Origin, base_hits, counts_unchanged, finish, lint_file, touches, was_reported};
    use super::Hit;

    const FILE: &str = "crates/ui-x/src/tiles.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "cleared-cache").collect()
    }

    /// The lines of the hits in a function that loads a texture, whose body starts on line 3.
    fn lines_of(body: &str) -> Vec<usize> {
        let src = format!("fn tile(ctx: &Context, key: Key) {{\nlet made = ctx.load_texture(name, image, options);\n{body}\n}}\n");
        hits_in(FILE, &src).iter().map(|h| h.line).collect()
    }

    const PLAIN: &str = "if c.len() > 256 {\n    c.clear();\n}\nc.insert(key, made);";

    #[test]
    fn a_texture_cache_emptied_at_a_limit_is_reported() {
        for (body, line) in [
            (PLAIN, 4),
            ("if c.len() > MAX && ready.iter().any(|item| { item.visible() }) {\nc.clear();\n}\nc.push(made);", 4),
            ("if c.len() > MAX && { ready() } {\nc.clear();\n}\nc.push(made);", 4),
            ("if ((c.len())) > MAX {\nc.clear();\n}\nc.push(made);", 4),
            ("if c.len() == MAX {\nc.clear();\n}\nc.push(made);", 4),
            ("if ready() && MAX == (c.len()) {\nc.clear();\n}\nc.push(made);", 4),
            ("if !!(c.len() > MAX) {\nc.clear();\n}\nc.push(made);", 4),
            ("if (c.len() <= MAX) == false {\nc.clear();\n}\nc.push(made);", 4),
            ("if !(MAX > c.len()) {\nc.clear();\n}\nc.push(made);", 4),
            ("if !(c.len() != MAX) {\nc.clear();\n}\nc.push(made);", 4),
            // One condition, written in two ways: both empty the full cache.
            ("if c.len() >= MAX || stale {\nc.clear();\n}\nc.push(made);", 4),
            ("if !(c.len() < MAX && !stale) {\nc.clear();\n}\nc.push(made);", 4),
            ("if { record_size(); c.len() == MAX } {\nc.clear();\n}\nc.push(made);", 4),
            ("if { if ready { record_size(); } c.len() == MAX } {\nc.clear();\n}\nc.push(made);", 4),
            ("if { let full = c.len() > MAX; full } {\nc.clear();\n}\nc.push(made);", 4),
            ("if c.len() > MAX {\nc.clear();\n}\nc.push((made).clone());", 4),
            ("if c.len() > MAX {\nc.clear();\n}\nc.push((key, (made)));", 4),
            ("if c.len() > MAX {\nc.clear();\n}\nc.push(ctx.load_texture(other, image, options).clone());", 4),
            ("CACHE.with(|c| {\nlet mut c = c.borrow_mut();\nif c.len() >= MAX {\nc.clear();\n}\nc.insert(key, made);\n});", 6),
            ("if CACHE.borrow().len() > MAX {\nCACHE.borrow_mut().clear();\n}\nCACHE.borrow_mut().insert(key, made);", 4),
            ("if !cache.contains_key(&key) && MAX <= cache.len() {\ncache.clear();\n}\ncache.insert(key, (tries, made.clone()));", 4),
            ("if 256 < cache\n.len() {\ncache.clear();\n}\ncache.push(made);", 5),
            ("if cache.contains_key(&key) {\nreturn;\n} else if cache.len() > 9 {\ncache.clear();\n}\ncache.insert(key, made);", 6),
            ("if c.len() > 9 {\nc.clear();\n}\nc.insert(key, ctx.load_texture(other, image, options));", 4),
            ("if c.len() > MAX {\nif can_evict {\nc.clear();\n}\n}\nc.push(made);", 5),
            ("if c.len() > MAX {\nrun(|| {\nc.clear();\n});\n}\nc.push(made);", 5),
            ("let tex = kept.draw(draw).map(|color| ctx.load_texture(name, color, options));\nif c.len() > MAX {\nc.clear();\n}\nc.push(tex);", 5),
        ] {
            assert_eq!(lines_of(body), [line], "{body}");
        }
    }

    #[test]
    fn a_cache_whose_declaration_names_a_texture_is_reported() {
        let src = "struct Tiles {\n    made: HashMap<Key, egui::TextureHandle>,\n}\nimpl Tiles {\n    fn sweep(&mut self) {\n        if self.made.len() > 256 {\n            self.made.clear();\n        }\n    }\n}\n";
        assert_eq!(hits_in(FILE, src).iter().map(|h| h.line).collect::<Vec<_>>(), [7]);
        let numbers = src.replace("made: HashMap<Key, egui::TextureHandle>", "made: HashMap<Key, u32>,\n    other: egui::TextureHandle");
        assert_ne!(src, numbers);
        assert!(hits_in(FILE, &numbers).is_empty(), "the list holds numbers");
        let beside = numbers + "struct Shown {\n    made: Vec<TextureHandle>,\n}\n";
        assert!(hits_in(FILE, &beside).is_empty(), "a list of another type has the same name");
        for (head, list, count) in [
            ("static MADE: Mutex<Vec<TextureHandle>> = Mutex::new(Vec::new());\nfn sweep() {", "MADE", 1),
            ("fn sweep(limit: usize, made: &mut Vec<TextureHandle>) {", "made", 1),
            ("fn sweep(made: &mut Vec<CachedTexture>) {", "made", 1),
            ("fn sweep(made: &mut Vec<Texture>) {", "made", 1),
            ("fn sweep(made: &mut Vec<TextureLease>) {", "made", 1),
            ("fn sweep(made: &mut Vec<egui::TextureId>) {", "made", 0),
            ("fn sweep(made: &mut HashMap<TextureId, u32>) {", "made", 0),
            ("fn sweep(made: &mut Vec<TextureOptions>) {", "made", 0),
            ("fn sweep(made: &mut Vec<egui::load::SizedTexture>) {", "made", 0),
            ("fn sweep(made: &mut Vec<CachedTextureInfo>) {", "made", 0),
            ("fn sweep(made: &mut Vec<TextureHandle>) {\n{ let made: Vec<u32> = Vec::new(); }", "made", 1),
            ("fn sweep(made: &mut Vec<u32>) {\n{ let made: Vec<TextureHandle> = Vec::new(); }", "made", 0),
            ("fn sweep(made: &mut Vec<TextureHandle>) {\nlet mut made: Vec<u32> = Vec::new();", "made", 0),
            ("fn sweep(made: &mut Vec<TextureHandle>) {\nlet mut made = vec![0u32];", "made", 0),
            ("fn sweep(made: &mut Vec<TextureHandle>) {\nlet (mut made, size) = (vec![0u32], 1);", "made", 0),
            ("fn sweep(made: &mut Vec<TextureHandle>) {\n{ let mut made = vec![0u32]; }", "made", 1),
            ("fn sweep(sizes: &[u32]) {\nlet mut made: Vec<TextureHandle> = Vec::new();", "made", 1),
        ] {
            let src = format!("{head}\nif {list}.len() > 9 {{\n{list}.clear();\n}}\n}}\n");
            assert_eq!(hits_in(FILE, &src).len(), count, "{src}");
        }
        let numbers = "fn sweep(made: &mut Vec<u32>, shown: &TextureHandle) {\nif made.len() > 9 {\nmade.clear();\n}\n}\n";
        assert!(hits_in(FILE, numbers).is_empty(), "the texture is the next parameter");
    }

    #[test]
    fn other_clears_are_not_reported() {
        for body in [
            // Another list is long.
            "if other.len() > 256 {\nc.clear();\n}\nc.insert(key, made);",
            "if all.c.len() > 256 {\nc.clear();\n}\nc.insert(key, made);",
            // Every entry is out of date.
            "if c.generation != now {\nc.clear();\n}\nc.insert(key, made);",
            "c.clear();\nc.insert(key, made);",
            "if c.len() > MAX {\nreturn;\n} else {\nc.clear();\n}\nc.push(made);",
            "if c.len() > MAX && { ready() } {\nreturn;\n} else {\nc.clear();\n}\nc.push(made);",
            "if c.len() > MAX {\nreturn;\n}\n{\nc.clear();\n}\nc.push(made);",
            "if c.len() > MAX {\nfn sweep(c: &mut Vec<TextureHandle>) {\nc.clear();\n}\n}",
            "if !(c.len() > LIMIT) {\nc.clear();\n}\nc.push(made);",
            "if (c.len() > MAX) == false {\nc.clear();\n}\nc.push(made);",
            "if false == (c.len() >= MAX) {\nc.clear();\n}\nc.push(made);",
            "if !!(c.len() < MAX) {\nc.clear();\n}\nc.push(made);",
            "if { record_size(); c.len() == 0 } {\nc.clear();\n}\nc.push(made);",
            "if !{ record_size(); c.len() == MAX } {\nc.clear();\n}\nc.push(made);",
            "if c.len() != MAX {\nc.clear();\n}\nc.push(made);",
            "if c.len() == 0 && ready() {\nc.clear();\n}\nc.push(made);",
            "if ready() && (0usize) == (c.len()) {\nc.clear();\n}\nc.push(made);",
            "if !(c.len() == MAX) {\nc.clear();\n}\nc.push(made);",
            "if !std::ops::Not::not(c.len() < MAX) {\nc.clear();\n}\nc.push(made);",
            "if !is_low((c.len()) < MAX) {\nc.clear();\n}\nc.push(made);",
            "if adjust(c.len()) > MAX {\nc.clear();\n}\nc.push(made);",
            "if (c.len() >> SHIFT) != 0 {\nc.clear();\n}\nc.push(made);",
            "if (MASK << c.len()) != 0 {\nc.clear();\n}\nc.push(made);",
            // The list holds numbers, in a function that also makes a texture.
            "if sizes.len() > 256 {\nsizes.clear();\n}\nsizes.push(side);\ntiles.insert(key, made);",
            "if sizes.len() > 256 {\nsizes.clear();\n}\nsizes.insert(made.id(), made.size());",
            "if ids.len() > 256 {\nids.clear();\n}\nids.push(ctx.load_texture(other, image, options).id());",
            "if ids.len() > 256 {\nids.clear();\n}\nids.push((made).id());",
            "if ids.len() > 256 {\nids.clear();\n}\nids.push(made.clone().id());",
            "if ids.len() > 256 {\nids.clear();\n}\nids.push((ctx.load_texture(other, image, options)).id());",
            "let id = ctx.load_texture(other, image, options).id();\nif ids.len() > MAX {\nids.clear();\n}\nids.push(id);",
            "let id = load_texture;\nif ids.len() > MAX {\nids.clear();\n}\nids.push(id);",
            "if ids.len() > MAX {\nids.clear();\n}\nids.push(load_texture);",
            // The limit keeps an entry out.
            "if c.len() < 256 {\nc.insert(key, made);\n}",
            // Only what this frame has not drawn goes.
            "if c.len() > 256 {\nc.retain(|_, tile| tile.seen == now);\n}",
        ] {
            assert_eq!(lines_of(body), [0; 0], "{body}");
        }
        // A list without textures, and code that does not ship.
        let names = format!("fn keep(c: &mut HashMap<Key, u32>) {{\n{PLAIN}\n}}\nfn show(texture: &TextureHandle) {{}}\n");
        assert!(hits_in(FILE, &names).is_empty());
        let test = format!("#[test]\nfn t() {{\nlet made = ctx.load_texture(name, image, options);\n{PLAIN}\n}}\n");
        assert!(hits_in(FILE, &test).is_empty());
    }

    #[test]
    fn a_module_that_only_ships_in_test_builds_is_left_out() {
        let src = format!("fn tile(ctx: &Context) {{\nlet made = ctx.load_texture(name, image, options);\n{PLAIN}\n}}\n");
        let count = |ctx: &Ctx| lint_file(FILE, &src, ctx).into_iter().filter(|h| h.rule.id() == "cleared-cache").count();
        assert_eq!(count(&Ctx::default()), 1);
        let ctx = Ctx { module_cfgs: [(FILE.to_owned(), vec!["test".to_owned()])].into(), ..Ctx::default() };
        assert_eq!(count(&ctx), 0);
    }

    #[test]
    fn the_hit_is_the_clear_and_takes_a_reason() {
        let src = "fn tile(ctx: &Context) {\nlet made = ctx.load_texture(name, image, options);\nif c.len() > MAX {\n    if can_evict {\n        c.clear();\n    }\n}\nc.push(made);\n}\n";
        let found = hits_in(FILE, src);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].note, "empties `c`, which holds textures, when it is full");
        assert_eq!((found[0].first, found[0].line), (3, 5));
        assert!(touches(&found[0], Some(&[5].into())));
        assert!(touches(&found[0], Some(&[3].into())), "the limit");
        assert!(!touches(&found[0], Some(&[2].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("cleared-cache") && failed.contains("TextureStore"), "{failed}");
        let allowed = src.replace("    c.clear", "    // test-lint: allow cleared-cache the pictures are of one frame\n    c.clear");
        assert_ne!(src, allowed);
        assert!(hits_in(FILE, &allowed).is_empty());
    }

    #[test]
    fn a_new_texture_counts_with_an_unchanged_clear() {
        let src = "fn keep(ctx: &Context) {\nif c.len() > MAX {\n    c.clear();\n}\nc.push(ctx.load_texture(name, image, options));\n}\n";
        let base = src.replace("ctx.load_texture(name, image, options)", "1");
        let known = base_hits([FILE].into(), &|_| Some(base.clone()), &Ctx::default());
        let found = hits_in(FILE, src);
        assert_eq!(found.len(), 1);
        let hit = &found[0];
        let origin = Origin { path: FILE.to_owned(), lines: (hit.line, hit.line), moved: false };
        assert!(!touches(hit, Some(&[5].into())));
        assert!(counts_unchanged(hit) && !was_reported(hit, Some(&origin), &known));
    }
}
