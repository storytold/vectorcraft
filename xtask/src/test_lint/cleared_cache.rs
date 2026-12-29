//! The `cleared-cache` rule: a cache of textures that is emptied when it is full.
//!
//! `if cache.len() > 256 { cache.clear(); }` before an `insert` drops every texture, also those that this
//! frame has drawn already. A window that shows more pictures than the limit makes all of them again on
//! each frame, and a texture that is freed before the frame is painted shows nothing.
//!
//! In code that ships, the rule reports `list.clear()` in the block of an `if` that compares `list.len()`
//! with `>` or `>=`, when the list holds textures: the function adds a value to it that comes from
//! `load_texture` or has a type that names a `Texture`, or the file declares `list` with such a type. It
//! does not find a limit that another function checks, a map that is replaced with a new one, a texture
//! added through `entry`, or a texture type that has another name in the file.

use super::flow::{Callable, Source, Span, arguments, callables, receiver, source, type_name};
use super::loops::{constant, is_word, shipped};
use super::name_scan::GROWS;
use super::shared_process::type_head;
use super::{File, Hit, Rule, angle_end, calls_at, contains, enclosing_open, is_ident, matching, norm, skip_ws, statement_start, words};

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b".clear") || !contains(&file.m, b"exture") {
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
        let made = |(from, to): Span| !words(m, b"load_texture", from, to).is_empty();
        let is_texture = |(name, at): (String, usize)| {
            declares_textures(m, own, &name, at) || matches!(source(m, &functions, &name, at), Some(Source::Let(value)) if made(value))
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
            let limit = limit_of(m, from, &list)?;
            let holders = functions.iter().filter(|f| f.scope.is_none() && f.span.0 < at && at < f.span.1);
            let own = holders.max_by_key(|f| f.span.0)?;
            (takes_textures(own, &list) || declares_textures(m, own, &list, at)).then(|| {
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
    names
        .filter(|(name, at)| {
            let next = skip_ws(m, at + name.len());
            m.get(next) != Some(&b'.') || is_word(m, skip_ws(m, next + 1), b"clone")
        })
        .collect()
}

/// Whether a value in `from..to` is a texture that is loaded there: not the `id()` of one.
fn loads_texture(m: &[u8], (from, to): Span) -> bool {
    words(m, b"load_texture", from, to).into_iter().any(|at| {
        let close = matching(m, skip_ws(m, at + "load_texture".len())).unwrap_or(to);
        m.get(skip_ws(m, close + 1)) != Some(&b'.')
    })
}

/// The code without its whitespace and the borrows of its cells: `self.tiles` of `self.tiles.borrow_mut()`.
fn unlocked(code: &[u8]) -> String {
    norm(code).replace(".borrow_mut()", "").replace(".borrow()", "")
}

/// The `if` that compares the length of `list` with a limit and has the statement at `at` in its block.
fn limit_of(m: &[u8], at: usize, list: &str) -> Option<usize> {
    if list.is_empty() {
        return None;
    }
    let open = enclosing_open(m, at).filter(|&open| m[open] == b'{')?;
    let start = words(m, b"if", statement_start(m, 0, open), open).pop()?;
    let condition = unlocked(&m[start + "if".len()..open]);
    let length = format!("{list}.len()");
    let limits = condition.match_indices(&length).any(|(at, _)| {
        let (before, after) = (&condition[..at], &condition[at + length.len()..]);
        // `other.tiles.len()` is the length of another list.
        let whole = !before.bytes().last().is_some_and(|c| is_ident(c) || c == b'.');
        whole && (after.starts_with('>') || before.ends_with('<') || before.ends_with("<="))
    });
    limits.then_some(start)
}

/// Whether `list`, which the function `own` uses at `at`, is declared with a type that names a texture: a field of the
/// function's own type (`self.tiles`), a local or a parameter, or a `static` of the file.
fn declares_textures(m: &[u8], own: &Callable, list: &str, at: usize) -> bool {
    let (name, (from, to)) = match list.strip_prefix("self.") {
        Some(field) => match fields_of(m, own) {
            Some(fields) => (field, fields),
            None => return false,
        },
        None if constant(list) => (list, (0, m.len())),
        None => (list, (own.span.0, at)),
    };
    if name.is_empty() || !name.bytes().all(is_ident) {
        return false;
    }
    let kinds = words(m, name.as_bytes(), from, to).into_iter().filter_map(|at| {
        let kind = skip_ws(m, at + name.len());
        (m.get(kind) == Some(&b':') && m.get(kind + 1) != Some(&b':')).then(|| (kind + 1, kind_end(m, kind + 1)))
    });
    // The last one before the use hides those above it.
    kinds.last().is_some_and(|(from, to)| contains(&m[from..to], b"Texture"))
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
    use super::super::{Ctx, finish, lint_file, touches};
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
            ("CACHE.with(|c| {\nlet mut c = c.borrow_mut();\nif c.len() >= MAX {\nc.clear();\n}\nc.insert(key, made);\n});", 6),
            ("if CACHE.borrow().len() > MAX {\nCACHE.borrow_mut().clear();\n}\nCACHE.borrow_mut().insert(key, made);", 4),
            ("if !cache.contains_key(&key) && MAX <= cache.len() {\ncache.clear();\n}\ncache.insert(key, (tries, made.clone()));", 4),
            ("if 256 < cache\n.len() {\ncache.clear();\n}\ncache.push(made);", 5),
            ("if cache.contains_key(&key) {\nreturn;\n} else if cache.len() > 9 {\ncache.clear();\n}\ncache.insert(key, made);", 6),
            ("if c.len() > 9 {\nc.clear();\n}\nc.insert(key, ctx.load_texture(other, image, options));", 4),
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
        for (head, list) in [
            ("static MADE: Mutex<Vec<TextureHandle>> = Mutex::new(Vec::new());\nfn sweep() {", "MADE"),
            ("fn sweep(limit: usize, made: &mut Vec<TextureHandle>) {", "made"),
        ] {
            let src = format!("{head}\nif {list}.len() > 9 {{\n{list}.clear();\n}}\n}}\n");
            assert_eq!(hits_in(FILE, &src).len(), 1, "{src}");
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
            // The list holds numbers, in a function that also makes a texture.
            "if sizes.len() > 256 {\nsizes.clear();\n}\nsizes.push(side);\ntiles.insert(key, made);",
            "if sizes.len() > 256 {\nsizes.clear();\n}\nsizes.insert(made.id(), made.size());",
            "if ids.len() > 256 {\nids.clear();\n}\nids.push(ctx.load_texture(other, image, options).id());",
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
    fn the_hit_is_the_clear_and_takes_a_reason() {
        let src = format!("fn tile(ctx: &Context) {{\nlet made = ctx.load_texture(name, image, options);\n{PLAIN}\n}}\n");
        let found = hits_in(FILE, &src);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].note, "empties `c`, which holds textures, when it is full");
        assert!(touches(&found[0], Some(&[4].into())));
        assert!(touches(&found[0], Some(&[3].into())), "the limit");
        assert!(!touches(&found[0], Some(&[2].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("cleared-cache") && failed.contains("TextureStore"), "{failed}");
        let allowed = src.replace("    c.clear", "    // test-lint: allow cleared-cache the pictures are of one frame\n    c.clear");
        assert_ne!(src, allowed);
        assert!(hits_in(FILE, &allowed).is_empty());
    }
}
