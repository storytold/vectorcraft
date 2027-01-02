//! Where a value in a test comes from: the `let` or the parameter behind a name, and the functions
//! and closures of a file with their calls.

use std::collections::BTreeSet;

use super::loops::{Loop, is_word, jump_target, loops};
use super::shared_process::{Scope, enclosing_brace, type_head};
use super::thread_spawn::ends_with_word;
use super::{
    File, angle_end, annotation_start, arm_binding, before_name, block_close, block_like_close, calls_at, closure_binding, closure_body_end,
    closure_body_start, closure_param_patterns, closure_params_end, enclosing_open, ends_with_keyword, for_binding, int_literal, is_assignment,
    is_ident, item_at, let_binding, let_pattern_end, matching, name_at, name_byte, norm, pattern_names, raw_start, skip_turbofish, skip_ws,
    split_args, statement_end, statement_start, turbofish_head, words,
};

pub(super) type Span = (usize, usize);

/// How many locals a function or a closure is followed through as a value.
const STEPS: usize = 8;

/// Words that [`locals`] does not take for names.
pub(super) const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "continue", "else", "false", "for", "if", "in", "let", "loop", "match", "move", "mut", "ref", "return", "true",
    "unsafe", "while",
];

/// The methods of a list or an iterator that give each item itself in its order. A `map` can give something else.
pub(super) const IN_ORDER: [&str; 9] = ["as_slice", "by_ref", "cloned", "copied", "enumerate", "inspect", "into_iter", "iter", "peekable"];

/// A function of the file, or a closure that a `let` binds to a name.
#[derive(Debug)]
pub(super) struct Callable {
    pub(super) name: String,
    /// The name of each parameter; a pattern is kept as it is written.
    pub(super) params: Vec<String>,
    /// From the `fn` or the `let` to the end of the body.
    pub(super) span: Span,
    /// The body.
    pub(super) body: Span,
    /// The code that can call a closure by its name. `None` for a function: see [`called`].
    pub(super) scope: Option<Span>,
}

/// Whether the function takes a `self`.
pub(super) fn is_method(c: &Callable) -> bool {
    c.params.first().is_some_and(|first| first.ends_with("self"))
}

/// Where the value of a name comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    /// The value of the `let` that binds the name alone.
    Let(Span),
    /// A parameter of a function or a closure: the index of each.
    Param(usize, usize),
}

/// The functions and the named closures of the masked source `m`.
pub(super) fn callables(m: &[u8]) -> Vec<Callable> {
    let names = |from: usize, to: usize| {
        let list = String::from_utf8_lossy(&m[from..to]);
        let name = |pattern: &str| pattern.trim().trim_start_matches("mut ").trim_start().to_owned();
        closure_param_patterns(&list).into_iter().map(name).collect::<Vec<_>>()
    };
    let functions = words(m, b"fn", 0, m.len()).into_iter().filter_map(|at| {
        let (name, _, open, close) = item_at(m, at)?;
        // The parameters come after the name and its generic arguments, whose bounds can hold a `(`.
        let after = skip_ws(m, skip_ws(m, at + "fn".len()) + name.len());
        let list = if m.get(after) == Some(&b'<') { skip_ws(m, angle_end(m, after)) } else { after };
        if m.get(list) != Some(&b'(') {
            return None;
        }
        Some(Callable {
            name: String::from_utf8_lossy(name).into_owned(),
            params: names(list + 1, matching(m, list)?),
            span: (at, close),
            body: (open, close),
            scope: None,
        })
    });
    let closures = words(m, b"let", 0, m.len()).into_iter().filter_map(|at| {
        let (name, (from, to)) = plain_let(m, at)?;
        let pipe = if m[from..].starts_with(b"move") { skip_ws(m, from + "move".len()) } else { from };
        let list = closure_params_end(m, pipe, to).filter(|_| m.get(pipe) == Some(&b'|'))?;
        let close = closure_body_end(m, pipe, to)?;
        Some(Callable { name, params: names(pipe + 1, list), span: (at, close), body: (list, close), scope: Some((to, block_close(m, at))) })
    });
    functions.chain(closures).collect()
}

/// The name that the `let` at `at` gives its whole value, without the `r#` of a raw one, and the value.
pub(super) fn plain_let(m: &[u8], at: usize) -> Option<(String, Span)> {
    let equals = let_pattern_end(m, at + "let".len());
    let pattern = m.get(at + "let".len()..equals).filter(|_| m.get(equals) == Some(&b'='))?.trim_ascii();
    let pattern = pattern.strip_prefix(b"mut ").unwrap_or(pattern).trim_ascii_start();
    let pattern = pattern.strip_prefix(b"r#").unwrap_or(pattern);
    let name = pattern.iter().take_while(|&&c| name_byte(c)).count();
    let rest = pattern[name..].trim_ascii_start();
    let typed = rest.first() == Some(&b':') && rest.get(1) != Some(&b':');
    (name > 0 && (rest.is_empty() || typed))
        .then(|| (String::from_utf8_lossy(&pattern[..name]).into_owned(), (skip_ws(m, equals + 1), statement_end(m, equals))))
}

/// The expression without the space around it and the `&` in front of it.
pub(super) fn unborrowed(m: &[u8], (from, to): Span) -> Span {
    let mut from = skip_ws(m, from).min(to);
    while from < to && m[from] == b'&' {
        from = skip_ws(m, from + 1).min(to);
        if m[from..to].starts_with(b"mut ") {
            from += "mut ".len();
        }
    }
    (from, from + m[from..to].trim_ascii_end().len())
}

/// The expression without the `&` in front of it and the parentheses around it. A tuple keeps its parentheses.
pub(super) fn bare(m: &[u8], span: Span) -> Span {
    let (mut from, mut to) = unborrowed(m, span);
    let groups = |(from, to): Span| split_args(m, from, to).len() == 1 && !m[from..to].trim_ascii_end().ends_with(b",");
    while from < to && m[from] == b'(' && matching(m, from) == Some(to - 1) && groups((from + 1, to - 1)) {
        (from, to) = unborrowed(m, (from + 1, to - 1));
    }
    (from, to)
}

/// Whether the name at `at` is the one that a `fn` declares, which [`calls_at`] also gives.
pub(super) fn is_declared(m: &[u8], at: usize) -> bool {
    let head = m[..at].trim_ascii_end();
    head.len() < at && head.strip_suffix(b"fn").is_some_and(|before| !before.last().copied().is_some_and(is_ident))
}

/// The index in `all` of the function or named closure that has `at` in its body. A closure that
/// no `let` binds belongs to the one around it.
pub(super) fn holder(all: &[Callable], at: usize) -> Option<usize> {
    (0..all.len()).filter(|&i| all[i].body.0 <= at && at <= all[i].body.1).max_by_key(|&i| all[i].body.0)
}

/// The index in `all` of what the call of `name` at `at` runs: the closure of that name in scope, or
/// the function. The modules and imports of the file lead to the one of several functions of the name,
/// and a call that they do not lead to one is left out. Two that a `cfg` tells apart are both given.
/// The only function of the name also takes a call without a path, which can come through a `*` import
/// of another file, and one whose path names its module or its type. A local or an import of the name
/// comes before it.
pub(super) fn called(file: &File, all: &[Callable], name: &str, at: usize) -> Vec<usize> {
    let m = &file.m;
    let start = path_start(m, at);
    let named: Vec<usize> = (0..all.len()).filter(|&i| all[i].name == name).collect();
    // A function in a function does not see the locals around it.
    let item = all.iter().filter(|c| c.scope.is_none() && c.body.0 < at && at < c.body.1).map(|c| c.span.0).max().unwrap_or(0);
    // `let make = destination;` can rename a callable of another name.
    let renamed = || {
        words(m, name.as_bytes(), item, at).into_iter().any(|own| {
            let head = m[..own].trim_ascii_end();
            [&b"let"[..], b"mut"].iter().any(|word| head.ends_with(word))
        })
    };
    if named.is_empty() && (start != at || !renamed()) {
        return named;
    }
    let imported = || words(m, b"use", 0, m.len()).into_iter().any(|at| !words(m, name.as_bytes(), at, statement_end(m, at)).is_empty());
    if start == at {
        // An import or a function in a block inside the one of the local comes before it there.
        let inner = |from: usize| {
            let import = || Scope::of_functions(file, name).importing_block(file, name, at);
            let function = |&i: &usize| {
                let around = enclosing_open(m, all[i].span.0).filter(|&open| m[open] == b'{');
                all[i].scope.is_none() && around.is_some_and(|open| from <= open && open < at && at < block_close(m, all[i].span.0))
            };
            named.iter().any(function) || imported() && import().is_some_and(|open| from <= open)
        };
        match binding(m, all, name, at).filter(|&(from, _)| from > item && !inner(from)).map(|(_, source)| source) {
            Some(Some(Source::Let(value))) => {
                let closure = |i: &usize| all[*i].scope.is_some() && all[*i].span.0 < value.0 && value.0 <= all[*i].body.0;
                if let Some(own) = named.iter().copied().find(closure) {
                    return vec![own];
                }
                // `let put = Rc::new(put);` keeps what the name runs, and `let put = &kit::other;` runs `other`.
                if let Some((before, _)) = locals(m, value).into_iter().find(|(_, own)| own == name) {
                    return called(file, all, name, before);
                }
                let (from, to) = unborrowed(m, value);
                let last = to - m[from..to].iter().rev().take_while(|&&c| is_ident(c)).count();
                let other = std::str::from_utf8(&m[last..to]).ok().filter(|other| !other.is_empty() && path_start(m, last) == from);
                return other.map_or(vec![], |other| called(file, all, other, last));
            }
            // A parameter, a pattern (`let (put, n) = …`), or a local that gets another value.
            Some(_) => return vec![],
            None => {}
        }
    }
    let functions: Vec<usize> = named.into_iter().filter(|&i| all[i].scope.is_none()).collect();
    let alone = functions.len() == 1 && start == at;
    if functions.is_empty() || alone && !imported() {
        return functions;
    }
    let scope = Scope::of_functions(file, name);
    let path = format!("{}{name}", String::from_utf8_lossy(&m[start..at]));
    let led = scope.leads_to(file, &path, at);
    if alone {
        let own = scope.declared(file, name, all[functions[0]].span.0);
        // `use crate::seed;` can be a `pub use` of the module that holds the function.
        let shared = |led: &[String]| led.split_last().is_some_and(|(last, module)| last == name && own.starts_with(module));
        let other = led.is_some_and(|led| !shared(&led)) && scope.imports(file, name, at);
        return if other { vec![] } else { functions };
    }
    let found: Vec<usize> =
        functions.iter().copied().filter(|&i| led.as_ref().is_some_and(|led| scope.declared(file, name, all[i].span.0) == *led)).collect();
    if !found.is_empty() {
        return found;
    }
    if let [only] = functions[..] {
        let from = all[only].span.0;
        let module = path.rsplit("::").nth(1).unwrap_or_default();
        let own = match type_head(m, from) {
            // `T::put(…)`, `<Kit as Case>::put(…)` and a path with another name of the type
            // (`use Kit as Tool`, `type Tool = Kit`) can run what a trait or an `impl` holds.
            Some((head, open)) => {
                let renames = |at: usize| {
                    let head = m[..at].trim_ascii_end();
                    [&b"as"[..], b"type"].iter().any(|word| head.strip_suffix(*word).is_some_and(|rest| !rest.last().copied().is_some_and(is_ident)))
                };
                module.is_empty()
                    || !words(m, b"trait", head, open).is_empty()
                    || !module.contains(|c: char| c.is_ascii_lowercase())
                    || words(m, module.as_bytes(), 0, m.len()).into_iter().any(renames)
            }
            None => led.is_none() && scope.declared(file, name, from).iter().rev().nth(1).is_some_and(|own| own == module),
        };
        if own {
            return functions;
        }
    }
    // `Kit::put(…)`, or `Self::put(…)` in an `impl` or the `trait` of the type.
    let kind = match path.rsplit("::").nth(1) {
        Some("Self") => all.iter().filter(|c| c.span.0 < at && at < c.span.1).find_map(|c| type_head(m, c.span.0)).map(|head| type_name(m, head)),
        kind => kind.map(str::to_owned),
    };
    let Some(kind) = kind.filter(|kind| !kind.is_empty()) else { return vec![] };
    let of_type = |i: &usize| type_head(m, all[*i].span.0).is_some_and(|(from, open)| !words(m, kind.as_bytes(), from, open).is_empty());
    let found: Vec<usize> = functions.into_iter().filter(of_type).collect();
    // Two of one type name, each in a module of its own, are not told apart.
    if found.len() == 1 { found } else { vec![] }
}

/// The `for` between the trait and the type in the head of an `impl`. The `for<'a>` of a bound or of a function
/// type is not one.
pub(super) fn trait_end(m: &[u8], (from, open): Span) -> Option<usize> {
    let names_lifetimes = |at: usize| {
        let list = skip_ws(m, at + "for".len());
        m.get(list) == Some(&b'<') && m.get(skip_ws(m, list + 1)) == Some(&b'\'')
    };
    words(m, b"for", from, open).into_iter().rfind(|&at| !names_lifetimes(at))
}

/// The `Kit` of the head `impl<T> Case for a::Kit<T>`, `impl a::Kit` or `trait Kit`.
pub(super) fn type_name(m: &[u8], head: Span) -> String {
    type_path(m, head).rsplit(':').next().unwrap_or_default().to_owned()
}

/// The type of [`type_name`] with the modules that the head gives it: `a::Kit`.
pub(super) fn type_path(m: &[u8], (from, open): Span) -> String {
    let end = |word: &[u8]| words(m, word, from, open).last().map(|&at| at + word.len());
    let of_trait = trait_end(m, (from, open)).map(|at| at + "for".len());
    let after = of_trait.or_else(|| end(b"impl")).or_else(|| end(b"trait")).map_or(open, |at| skip_ws(m, at));
    let start = if m[after] == b'<' { skip_ws(m, angle_end(m, after)) } else { after };
    let mut path = String::new();
    let mut at = start.min(open);
    loop {
        let separator = if m[at..open].starts_with(b"::") { "::" } else { "" };
        let (from, to) = name_at(&m[..open], at + separator.len());
        if from == to || separator.is_empty() && !path.is_empty() {
            return path;
        }
        path.push_str(separator);
        path.push_str(&String::from_utf8_lossy(&m[from..to]));
        // The `::` can have whitespace around it.
        at = skip_ws(m, to).min(open);
    }
}

/// The lines of the `use` statements that lead a name in `code` to the function it stands for, among the names
/// that a function of the file has. `run` is the source, or the part of it that runs, and `happens` tells whether
/// the name at an offset runs in the span of `code` that it is in.
pub(super) fn import_lines(file: &File, run: &[u8], all: &[Callable], code: &[Span], happens: &dyn Fn(usize, Span) -> bool) -> Vec<usize> {
    let m = &file.m;
    let names: BTreeSet<&str> = all.iter().filter(|c| c.scope.is_none()).map(|c| c.name.as_str()).collect();
    let bound = |name: &str, at: usize| binding(m, all, name, at).filter(|_| path_start(m, at) == at).map(|(_, source)| source);
    let mut code = code.to_vec();
    let mut next = 0;
    while let Some(&(from, to)) = code.get(next) {
        next += 1;
        for (at, name, _) in calls_at(run, from, to).into_iter().filter(|(_, _, method)| !method) {
            // `let run = opened;` before a call of `run`.
            if let Some(Some(Source::Let(value))) = bound(&name, at)
                && !code.contains(&value)
                && happens(at, (from, to))
            {
                code.push(value);
            }
        }
    }
    let mut uses: BTreeSet<Span> = BTreeSet::new();
    for name in names {
        let refers = |at: usize| {
            let (head, after) = (m[..at].trim_ascii_end(), skip_ws(m, at + name.len()));
            let member = head.ends_with(b".") && !head.ends_with(b"..");
            // The field of `Flag { shown: true }`, or the module of `shown::other`.
            let label = m.get(after) == Some(&b':') && skip_turbofish(m, after) == after;
            !member && !label && !head.ends_with(b"fn") && !binds(m, at) && bound(name, at).is_none()
        };
        let mut places = vec![];
        for &(from, to) in &code {
            places.extend(words(run, name.as_bytes(), from, to).into_iter().filter(|&at| refers(at) && happens(at, (from, to))));
        }
        if places.is_empty() {
            continue;
        }
        let scope = Scope::of_functions(file, name);
        for at in places {
            let path = format!("{}{name}", String::from_utf8_lossy(&m[path_start(m, at)..at]));
            uses.extend(scope.led_by(file, &path, at));
        }
    }
    uses.into_iter().flat_map(|(from, to)| file.lines.of(from)..=file.lines.of(to)).collect()
}

/// Where the path that ends with the name at `at` starts: `a::b::name`. The `:` of a label is no part of it, as in
/// `json!({"n":name()})`.
pub(super) fn path_start(m: &[u8], at: usize) -> usize {
    let mut from = at;
    loop {
        from -= match m[..from].last() {
            Some(&c) if is_ident(c) => 1,
            _ if m[..from].ends_with(b"::") => 2,
            _ => return from,
        };
    }
}

/// Where the path that ends with the name at `at` starts, and the names before that one, each with its `::` and without
/// its generic arguments and the `r#` of a raw one: `a::Kind::` for the `Sized` of `a::Kind::<u8>::Sized`.
pub(super) fn path_before(m: &[u8], at: usize) -> (usize, String) {
    let (mut start, mut names) = (raw_start(m, at), vec![]);
    while let Some(head) = m[..start].trim_ascii_end().strip_suffix(b"::") {
        let named = turbofish_head(head.trim_ascii_end());
        let from = named.iter().rposition(|&c| !name_byte(c)).map_or(0, |i| i + 1);
        let name = String::from_utf8_lossy(&named[from..]).into_owned();
        let raw = raw_start(m, from);
        // `return ::a::name` and `<T as Kit>::name`, and not `r#return::name`.
        if name.is_empty() || raw == from && KEYWORDS.contains(&name.as_str()) {
            start = head.len();
            names.push(String::new());
            break;
        }
        start = raw;
        names.push(name);
    }
    (start, names.iter().rev().map(|name| format!("{name}::")).collect())
}

/// The arguments of each call of the function or closure `callee` of `all`, with the offset of the name.
/// A call by the name of a local that renames it (`let run = check;`) is one of them.
pub(super) fn calls_of(file: &File, all: &[Callable], callee: usize) -> Vec<(usize, Vec<Span>)> {
    let m = &file.m;
    let (from, to) = all[callee].scope.unwrap_or((0, m.len()));
    let mut names = vec![all[callee].name.clone()];
    let mut next = 0;
    while let Some(name) = names.get(next).cloned() {
        next += 1;
        for at in words(m, name.as_bytes(), from, to) {
            let start = skip_ws(m, statement_start(m, 0, at));
            let given = m[start..].starts_with(b"let ").then(|| plain_let(m, start)).flatten();
            // The value is the name alone, or a path that ends with it.
            let renames = |value: Span| unborrowed(m, value) == (path_start(m, at), at + name.len());
            if let Some((alias, _)) = given.filter(|(alias, value)| renames(*value) && !names.contains(alias)) {
                names.push(alias);
            }
        }
    }
    calls_at(m, from, to)
        .into_iter()
        .filter(|(at, name, method)| {
            !method && names.contains(name) && !m[..*at].trim_ascii_end().ends_with(b"fn") && called(file, all, name, *at).contains(&callee)
        })
        .map(|(at, _, _)| (at, arguments(m, at)))
        .collect()
}

/// Where the function or the closure `own` runs: its calls, and for one in a function of the file
/// also where its name is a value (`list.iter().for_each(put)`).
pub(super) fn runs(file: &File, all: &[Callable], own: usize) -> Vec<usize> {
    let (m, Callable { name, span, body, scope, .. }) = (&file.m, &all[own]);
    // `let _ = || …;` drops the closure.
    if name == "_" {
        return vec![];
    }
    let nested = || all.iter().any(|c| c.body.0 < span.0 && span.1 < c.body.1);
    let scope = scope.or_else(|| enclosing_open(m, span.0).filter(|_| nested()).map(|open| (open + 1, block_close(m, span.0))));
    let value = |at: usize| match binding(m, all, name, at) {
        Some((_, Some(Source::Let((from, to))))) => from <= body.0 && body.0 < to,
        Some(_) => false,
        None => m[span.0..].starts_with(b"fn"),
    };
    let values = scope.map_or(vec![], |scope| locals(m, scope)).into_iter().filter(|(at, own)| own == name && value(*at) && !binds(m, *at));
    let mut found: Vec<usize> = calls_of(file, all, own).into_iter().map(|(at, _)| at).collect();
    found.extend(values.flat_map(|(at, _)| value_runs(file, all, (at, at + name.len()), 0)));
    // A call through a local that renames it is found both ways.
    found.sort_unstable();
    found.dedup();
    found
}

/// Whether the name at `at` is in the pattern of a `let`, which gives it to another value.
pub(super) fn binds(m: &[u8], at: usize) -> bool {
    // The name after `let` or `let mut`; `&mut put` is a value.
    let head = m[..at].trim_ascii_end();
    let start = skip_ws(m, statement_start(m, 0, at));
    let word = head.strip_suffix(b"mut").unwrap_or(head).trim_ascii_end().strip_suffix(b"let");
    word.is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c) || c == b'\''))
        || m[start..].starts_with(b"let ") && at < let_pattern_end(m, start + "let".len())
}

/// The innermost closure around `at` that no `let` binds to a name, inside its [`holder`]: from its
/// parameters or its `move` to the end of its body.
pub(super) fn unnamed(m: &[u8], all: &[Callable], at: usize) -> Option<Span> {
    let from = holder(all, at).map_or(0, |own| all[own].body.0 + 1);
    (from..at).rev().filter(|&pipe| m[pipe] == b'|').find_map(|pipe| {
        let head = m[..pipe].trim_ascii_end();
        let moved = head.strip_suffix(b"move").filter(|head| !head.last().copied().is_some_and(is_ident));
        // `a | b` and `a || b` come after an operand.
        let opens = matches!(head.last(), Some(b'(' | b'[' | b'{' | b',' | b'=' | b';' | b':' | b'&'))
            || [&b"=>"[..], b"&mut", b"return"].iter().any(|before| head.ends_with(before));
        if moved.is_none() && !opens {
            return None;
        }
        let end = closure_params_end(m, pipe, at)?;
        let close = closure_body_end(m, pipe, m.len())?;
        (end < at && at <= close).then_some((moved.map_or(pipe, <[u8]>::len), close + 1))
    })
}

/// Whether the code at `at` is in a closure without a name that nothing runs: `Some(|| put());`.
pub(super) fn never_runs(file: &File, all: &[Callable], at: usize) -> bool {
    unnamed(&file.m, all, at).is_some_and(|own| value_runs(file, all, own, 0).into_iter().all(|run| never_runs(file, all, run)))
}

/// Where the function or the closure that is the expression `value` runs: where it is written, or where
/// the local that a `let` gives it to runs, also in a `Some(…)`, a `Box::new(…)`, a tuple, a list or a
/// field. `drop(put)`, a statement of its own and a local that nothing uses do not run it.
pub(super) fn value_runs(file: &File, all: &[Callable], value: Span, steps: usize) -> Vec<usize> {
    let m = &file.m;
    let written = vec![value.0];
    if steps > STEPS {
        return vec![];
    }
    let (mut from, mut to) = value;
    loop {
        let mut head = m[..from].trim_ascii_end();
        let mutable = head.strip_suffix(b"mut").map(<[u8]>::trim_ascii_end).filter(|head| head.ends_with(b"&"));
        head = mutable.unwrap_or(head);
        head = head.strip_suffix(b"&").map_or(head, <[u8]>::trim_ascii_end);
        // `Box::new(put) as Box<dyn Fn()>`
        to = skip_ws(m, to);
        if m[to..].starts_with(b"as ") {
            while m.get(to).is_some_and(|c| !matches!(c, b',' | b';' | b')' | b']' | b'}')) {
                to = if matches!(m[to], b'(' | b'[' | b'{') { matching(m, to).map_or(m.len(), |close| close + 1) } else { to + 1 };
            }
        }
        let after = m.get(to).copied();
        let last = head.last().copied();
        // Anything else around it can run it: `put()`, `kept.unwrap()()`, `if let Some(put) = kept {`.
        if !matches!(last, None | Some(b'(' | b'[' | b',' | b':' | b'=' | b';' | b'{' | b'}'))
            || !matches!(after, Some(b',' | b')' | b']' | b'}' | b';'))
        {
            return written;
        }
        if after == Some(b';') && last == Some(b'=') {
            let start = skip_ws(m, statement_start(m, 0, from));
            let given = m[start..].starts_with(b"let ") && let_pattern_end(m, start + "let".len()) + 1 == head.len();
            return if given { local_runs(file, all, start, to, steps) } else { written };
        }
        if after == Some(b';') && matches!(last, None | Some(b';' | b'{' | b'}')) {
            return vec![];
        }
        let Some((open, close)) = enclosing_open(m, from).and_then(|open| Some((open, matching(m, open)?))) else { return written };
        let end = m[..open].trim_ascii_end().len();
        let path = path_start(m, end);
        if m[open] == b'{' {
            // `Kit { put: put }`, not a block.
            if last != Some(b':') || !keeps(m, &norm(&m[path..end])) {
                return written;
            }
            from = path;
        } else if m[..end].ends_with(b"vec!") {
            from = end - "vec!".len();
        } else if path == end {
            // A tuple, a list or parentheses, not `kept[0](put)`.
            if m[..end].last().is_some_and(|c| matches!(c, b')' | b']' | b'>' | b'?' | b'!')) {
                return written;
            }
            from = open;
        } else if m[open] == b'[' || m[..path].trim_ascii_end().ends_with(b".") {
            return written;
        } else if std_drop(file, all, (path, end)) {
            return vec![];
        } else if keeps(m, &norm(&m[path..end])) {
            from = path;
        } else {
            return written;
        }
        to = close + 1;
    }
}

/// Whether what the path makes only keeps what it gets: `Some`, the `new` of a type of the standard
/// library, or a struct or an enum of the file. One with a `Drop` can run it, such as a guard, and so
/// can a type of another file.
fn keeps(m: &[u8], path: &str) -> bool {
    let mut parts = path.rsplit("::");
    let (name, owner) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    if matches!(name, "Some" | "Ok" | "Err") {
        return true;
    }
    if name == "new" {
        return matches!(owner, "Box" | "Rc" | "Arc" | "Cell" | "RefCell" | "Mutex" | "RwLock");
    }
    // `Kit::run(put)` can run it.
    if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
        return false;
    }
    // `Kit::Put` is a variant of `Kit`.
    let kind = if owner.starts_with(|c: char| c.is_ascii_uppercase()) { owner } else { name };
    let named = |from: usize| {
        let from = skip_ws(m, from);
        let path = &m[from..from + m[from..].iter().take_while(|&&c| is_ident(c) || c == b':').count()];
        path.rsplit(|&c| c == b':').next() == Some(kind.as_bytes())
    };
    let declared = [&b"struct"[..], b"enum"].iter().any(|word| words(m, word, 0, m.len()).into_iter().any(|at| named(at + word.len())));
    let drops = |at: usize| {
        let after = skip_ws(m, at + "Drop".len());
        m[after..].starts_with(b"for") && named(after + "for".len())
    };
    declared && !words(m, b"Drop", 0, m.len()).into_iter().any(drops)
}

/// Where what the `let` at `start` gives its locals runs, from the end of the statement at `end` on.
fn local_runs(file: &File, all: &[Callable], start: usize, end: usize, steps: usize) -> Vec<usize> {
    let m = &file.m;
    let pattern = start + "let".len();
    let pattern = String::from_utf8_lossy(&m[pattern..annotation_start(m, pattern, let_pattern_end(m, pattern))]);
    let mut found = vec![];
    for name in pattern_names(&pattern) {
        // Not a field, a method, a label or an item of a path, nor another local of the name.
        let own = |at: &usize| {
            let (head, after) = (m[..*at].trim_ascii_end(), skip_ws(m, at + name.len()));
            let member = head.ends_with(b".") && !head.ends_with(b"..") || head.ends_with(b"::");
            let label = m[after..].starts_with(b":") || m[after..].starts_with(b"!") && !m[after..].starts_with(b"!=");
            // `fix = None;`, which can be in an `if`, does not run it.
            let set = is_assignment(m, after) && matches!(head.last(), Some(b';' | b'{' | b'}'));
            !member && !label && !set && !binds(m, *at) && binding(m, all, &name, *at).is_some_and(|(at, _)| at == start)
        };
        for at in words(m, name.as_bytes(), end, block_close(m, start)).into_iter().filter(own) {
            found.extend(value_runs(file, all, (at, at + name.len()), steps + 1));
        }
    }
    found
}

/// Whether the path names the `drop` of the standard library, and not one that can run its argument.
pub(super) fn std_drop(file: &File, all: &[Callable], (from, to): Span) -> bool {
    let m = &file.m;
    let text = norm(&m[from..to]);
    let std = |path: &str| matches!(path, "std::mem::drop" | "core::mem::drop");
    // `::std` is the crate also where the file has a module of that name.
    if let Some(path) = text.strip_prefix("::") {
        return std(path);
    }
    let (first, last) = (text.split("::").next().unwrap_or_default(), text.rsplit("::").next());
    if last != Some("drop") {
        return false;
    }
    // A function `drop`, a module `mem` or an import of the first name counts where this call can see it.
    // The `drop` of an `impl Drop` runs only by a path.
    let scope = Scope::of_functions(file, "drop");
    match scope.leads_to(file, &text, from) {
        Some(path) if !std(&path.join("::")) => return false,
        None if !std(&text) && !matches!(text.as_str(), "drop" | "mem::drop") || scope.imports(file, first, from) => return false,
        _ => {}
    }
    text != "drop" || binding(m, all, "drop", from).is_none()
}

/// The arguments of the call whose name starts at `at`, after its generic arguments.
pub(super) fn arguments(m: &[u8], at: usize) -> Vec<Span> {
    let name = m[at..].iter().take_while(|&&c| is_ident(c) || c >= 0x80).count();
    let open = skip_turbofish(m, skip_ws(m, at + name));
    let close = matching(m, open).filter(|_| m[open] == b'(');
    close.map_or(vec![], |close| split_args(m, open + 1, close))
}

/// The function or closure that the whole expression calls (`a::b(c)`), and where its name starts.
/// `None` for a method, a macro and an expression around a call.
pub(super) fn whole_call(m: &[u8], span: Span) -> Option<(usize, String)> {
    let (from, to) = unborrowed(m, span);
    let call = calls_at(m, from, to).into_iter().find(|(at, name, method)| !method && !name.ends_with('!') && path_start(m, *at) == from);
    let (at, name, _) = call?;
    let open = skip_turbofish(m, skip_ws(m, at + name.len()));
    (matching(m, open) == Some(to - 1)).then_some((at, name))
}

/// Whether `path` is written as the `Some` of an `Option`: alone, after the type, or with the modules of the standard
/// library in front of the type.
pub(super) fn is_some(path: &str) -> bool {
    matches!(path.strip_prefix("::").unwrap_or(path), "Some" | "Option::Some" | "std::option::Option::Some" | "core::option::Option::Some")
}

/// Where the body of the closure in `span` starts: `read()` in `|| read()` and in `move |from| read()`. `None` for
/// everything else.
pub(super) fn closure_body(m: &[u8], (from, to): Span) -> Option<usize> {
    let from = skip_ws(m, from);
    let pipe = if is_word(m, from, b"move") { skip_ws(m, from + "move".len()) } else { from };
    let end = closure_params_end(m, pipe, to).filter(|_| m[pipe] == b'|')?;
    Some(closure_body_start(m, end, to))
}

/// The `=>` of the `match` arm whose body has `at`, when it comes after `from`. One in brackets that close before `at`
/// belongs to another `match`.
pub(super) fn arm_arrow(m: &[u8], from: usize, at: usize) -> Option<usize> {
    let mut at = at;
    while at > from {
        at = match m[at - 1] {
            b')' | b']' | b'}' => enclosing_open(m, at - 1)?,
            b'(' | b'[' | b'{' => return None,
            _ if m[from..at].ends_with(b"=>") => return Some(at - "=>".len()),
            _ => at - 1,
        };
    }
    None
}

/// Where the expression starts that ends with the braces from `open`: at the `if`, the `match`, the loop or the
/// `unsafe` of a block, at the path of a struct or the name of a macro, or at the `{` of a plain block.
fn braced_start(m: &[u8], open: usize) -> usize {
    let close = matching(m, open);
    let mut start = open;
    // `unsafe { … }`, `async move { … }`
    while let Some(word) = ["async", "const", "loop", "move", "unsafe"].iter().find(|word| ends_with_word(m[..start].trim_ascii_end(), word)) {
        start = m[..start].trim_ascii_end().len() - word.len();
    }
    // Back to the start of the statement or of the arm. An `if` ends with the last of its `else` blocks.
    let mut at = start;
    while at > 0 && !matches!(m[at - 1], b';' | b'(' | b'[' | b'{') && !m[..at].ends_with(b"=>") {
        at = match m[at - 1] {
            b')' | b']' | b'}' => match enclosing_open(m, at - 1) {
                Some(open) => open,
                None => break,
            },
            _ => at - 1,
        };
        if [&b"for"[..], b"if", b"match", b"while"].iter().any(|word| is_word(m, at, word)) && block_like_close(m, at) == close {
            start = at;
        }
    }
    if start < open {
        return start;
    }
    // `kit::Kit { … }`, `json! { … }`
    let head = m[..open].trim_ascii_end();
    name_before(head.strip_suffix(b"!").unwrap_or(head)).map_or(open, |name| path_start(m, name))
}

/// Where the name that `head` ends with starts. `None` for a keyword.
pub(super) fn name_before(head: &[u8]) -> Option<usize> {
    let name = head.len() - head.iter().rev().take_while(|&&c| name_byte(c)).count();
    (name < head.len() && !KEYWORDS.iter().any(|word| word.as_bytes() == &head[name..])).then_some(name)
}

/// The whole expression that has the block or the braces from `open`, with all the blocks of an `if`.
pub(super) fn block_expression(m: &[u8], open: usize) -> Option<Span> {
    let close = matching(m, open)?;
    let next = skip_ws(m, close + 1);
    if !is_word(m, next, b"else") {
        return Some((braced_start(m, open), close + 1));
    }
    let close = block_like_close(m, skip_ws(m, next + "else".len()))?;
    Some((braced_start(m, enclosing_open(m, close)?), close + 1))
}

/// The expression that the method at `at` is called on: `app.panels[0].rows()` in `app.panels[0].rows().len()`, and
/// the whole of `if a { b } else { c }` in `if a { b } else { c }.len()`. The start of a range is no part of it:
/// `rows` in `0..rows.len()`.
pub(super) fn receiver(m: &[u8], at: usize) -> Span {
    let dotted = |code: &[u8]| code.ends_with(b".") && !code.ends_with(b"..");
    let head = before_name(m, at);
    let end = if dotted(head) { head[..head.len() - 1].trim_ascii_end().len() } else { at };
    let mut from = end;
    while let Some(&c) = m[..from].last() {
        let before = m[..from].trim_ascii_end();
        from = match c {
            b')' | b']' => match enclosing_open(m, from - 1) {
                // `vec![1]`: the `!` of a macro.
                Some(open) if m[..open].strip_suffix(b"!").and_then(<[u8]>::last).is_some_and(|&c| is_ident(c)) => open - 1,
                Some(open) => open,
                None => break,
            },
            // The `}` of a statement before the name has no `.` after it.
            b'}' if matches!(m.get(skip_ws(m, from)), Some(b'.' | b'?')) => match enclosing_open(m, from - 1) {
                Some(open) => braced_start(m, open),
                None => break,
            },
            b'.' | b'?' if !m[..from].ends_with(b"..") => from - 1,
            b':' if m[..from].ends_with(b"::") => from - 2,
            // A name can have letters outside ASCII or be raw (`r#type`).
            _ if is_ident(c) || c >= 0x80 || m[..from].ends_with(b"r#") => from - 1,
            // A chain over several lines.
            _ if c.is_ascii_whitespace() && (dotted(before) || m[from..end].starts_with(b".")) => before.len(),
            _ => break,
        };
    }
    (from, end)
}

/// The value that the function or closure gives, when its body is one expression.
pub(super) fn value_of(m: &[u8], callable: &Callable) -> Option<Span> {
    let (open, close) = callable.body;
    let from = if callable.scope.is_some() { closure_body_start(m, open, close + 1) } else { open };
    let (from, to) = if m[from] == b'{' && matching(m, from) == Some(close) { (from + 1, close) } else { (from, close + 1) };
    (!m[from..to].contains(&b';')).then_some((from, to))
}

/// The operators that change the value on their left.
const COMPOUND: [&str; 10] = ["+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>="];

/// Where the value of `name` at `pos` comes from. `None` for a name that a loop, a `match` arm, a
/// pattern or a closure without a name binds, for one that gets another value before `pos`, and for one from outside the function.
pub(super) fn source(m: &[u8], all: &[Callable], name: &str, pos: usize) -> Option<Source> {
    binding(m, all, name, pos)?.1
}

/// What binds `name` at `pos`: where it is, and its [`source`] when the name leads to one. `None` when
/// nothing in the function binds it.
pub(super) fn binding(m: &[u8], all: &[Callable], name: &str, pos: usize) -> Option<(usize, Option<Source>)> {
    let (from, first) = binder(m, all, name, pos)?;
    Some((from, first.filter(|_| writes(m, all, name, (from, pos)).next().is_none())))
}

/// The assignments before `pos` that change the local `name` which is bound at `from`, as [`binding`] gives it: where
/// each names the local, and its operator. In a pattern (`(id, other) = …`) the operator comes after the pattern.
pub(super) fn writes<'a>(m: &'a [u8], all: &'a [Callable], name: &'a str, (from, pos): Span) -> impl Iterator<Item = Span> + 'a {
    words(m, name.as_bytes(), from, pos).into_iter().filter_map(move |at| {
        let equals = skip_ws(m, at + name.len());
        let head = before_name(m, at);
        // `last *= 2` too.
        let gets = is_assignment(m, equals) || COMPOUND.iter().any(|op| m[equals..].starts_with(op.as_bytes()));
        // At the start of a statement, or as the whole body of a `match` arm or a closure.
        let starts = head.ends_with(b"=>") || head.last().is_some_and(|c| matches!(c, b';' | b'{' | b'}' | b'|'));
        let plain = (gets && starts).then_some(equals);
        let equals = plain.or_else(|| destructured(m, (head.len(), at + name.len()))).filter(|&equals| equals < pos)?;
        // `Some(mut id) => id = "b"` gives a value to the `id` of the arm, not to the one around the `match`, and in
        // `let id = { id = "b"; "c" };` it goes to an older `id`.
        let is_own = binder(m, all, name, at).is_some_and(|(own, _)| own == from) && changes(m, all, at, pos);
        is_own.then_some((at, equals))
    })
}

/// The methods of the standard library that change the text or the path they are called on.
const CHANGES_TEXT: &[&str] = &[
    "as_mut",
    "as_mut_os_string",
    "as_mut_str",
    "clear",
    "clone_from",
    "drain",
    "extend",
    "get_mut",
    "insert",
    "insert_str",
    "make_ascii_lowercase",
    "make_ascii_uppercase",
    "pop",
    "push",
    "push_str",
    "remove",
    "replace_range",
    "retain",
    "set_extension",
    "set_file_name",
    "split_off",
    "truncate",
    "write_char",
    "write_str",
];

/// Whether the code borrows the local that ends at `end` to change it, without a `&mut`: as the receiver of one of
/// [`CHANGES_TEXT`], or as what a `write!` writes to. `before` is the code before the local.
fn is_changed_in_place(m: &[u8], before: &[u8], end: usize) -> bool {
    let written = || {
        let name = before.strip_suffix(b"(").and_then(|head| head.trim_ascii_end().strip_suffix(b"!")).map(<[u8]>::trim_ascii_end);
        name.is_some_and(|name| ["write", "writeln"].iter().any(|own| ends_with_word(name, own)))
    };
    let dot = skip_ws(m, end);
    if m.get(dot) != Some(&b'.') {
        return m.get(dot) == Some(&b',') && written();
    }
    // `other.tag` is a field, and `..tag` is the end of a range.
    let member = before.ends_with(b".") && !before.ends_with(b"..") || before.ends_with(b"::");
    let method = skip_ws(m, dot + 1);
    let method_end = method + m[method..].iter().take_while(|&&c| is_ident(c)).count();
    !member && m.get(skip_ws(m, method_end)) == Some(&b'(') && CHANGES_TEXT.iter().any(|name| name.as_bytes() == &m[method..method_end])
}

/// The places before `pos` that borrow the local `name`, which is bound at `from`, to change it: with `&mut`, or with a
/// call that borrows it by itself, as `name.push_str("b")` does. What gets the borrow can change the value.
pub(super) fn lent<'a>(m: &'a [u8], all: &'a [Callable], name: &'a str, (from, pos): Span) -> impl Iterator<Item = usize> + 'a {
    words(m, name.as_bytes(), from, pos).into_iter().filter(move |&at| {
        let before = before_name(m, at);
        let mut head = before;
        while let Some(before) = head.strip_suffix(b"(") {
            head = before.trim_ascii_end();
        }
        let borrowed = head.strip_suffix(b"mut").map(<[u8]>::trim_ascii_end);
        let borrowed = borrowed.map(|head| head.strip_suffix(b"raw").map_or(head, <[u8]>::trim_ascii_end));
        (borrowed.is_some_and(|head| head.ends_with(b"&")) || is_changed_in_place(m, before, at + name.len()))
            && !binds(m, at)
            && binder(m, all, name, at).is_some_and(|(own, _)| own == from)
            && changes(m, all, at, pos)
    })
}

/// The `{` of the innermost loop around `pos` that can change the local `name` for its next turn: it assigns or lends the
/// local after `pos`. The local is bound at `from` and has the value that the code at `at` gives it. A loop that runs that
/// code again in each turn is left out, and so is one that has no turn after the change.
pub(super) fn changed_by_loop(m: &[u8], all: &[Callable], name: &str, (from, at): Span, pos: usize) -> Option<usize> {
    let found = loops(m);
    let changes_it = |turn: &&Loop| {
        // The `place` of a change, and where the code after it starts.
        let goes_on_after = |place: usize, after: usize| {
            let start = skip_ws(m, statement_start(m, 0, place));
            let leaves = is_word(m, start, b"break") || is_word(m, start, b"return");
            place > pos && if leaves { jumps_to_next_turn(m, all, start, turn) } else { has_next_turn(m, all, after, turn) }
        };
        // The local has its new value when the whole assignment has run.
        let assigned = |place: usize| statement_end(m, place).min(block_close(m, place));
        let body = (from, turn.close);
        writes(m, all, name, body).any(|(place, _)| goes_on_after(place, assigned(place)))
            || lent(m, all, name, body).any(|place| goes_on_after(place, place))
    };
    let changed = found.iter().filter(|turn| turn.repeats(pos) && !turn.repeats(at) && !turn.is_single(m)).filter(changes_it);
    changed.map(|turn| turn.open).max()
}

/// Whether the loop `turn` can start another turn when its code goes on at `at`. It cannot when all ways from there end
/// with a `return` or with a `break` out of the loop.
fn has_next_turn(m: &[u8], all: &[Callable], at: usize, turn: &Loop) -> bool {
    let mut from = at.max(turn.open + 1);
    while let Some(open) = enclosing_brace(m, from).filter(|&open| open >= turn.open) {
        let (Some(close), Some((start, end))) = (matching(m, open), block_expression(m, open)) else { return true };
        // What follows an arm in the braces of a `match` is another arm.
        if !is_word(m, start, b"match") {
            let is_last = |&jump: &usize| {
                let starts = m[..jump].trim_ascii_end().last().is_some_and(|c| matches!(c, b';' | b'{' | b'}'));
                starts && enclosing_open(m, jump) == Some(open)
            };
            let last = jumps(m, (from, close)).into_iter().find(is_last);
            // An inner loop can run the code before `from` in its next turn.
            let is_inner_loop = open > turn.open && [&b"for"[..], b"loop", b"while"].iter().any(|word| is_word(m, start, word));
            let first = if is_inner_loop && last.is_none() { open + 1 } else { from };
            if skips_to_next_turn(m, all, (first, last.unwrap_or(close)), turn) {
                return true;
            }
            if let Some(last) = last {
                return jumps_to_next_turn(m, all, last, turn);
            }
        }
        if open == turn.open {
            return true;
        }
        from = end;
    }
    true
}

/// The places of each `break`, `continue` and `return` in `m[from..to]`, in their order.
fn jumps(m: &[u8], (from, to): Span) -> Vec<usize> {
    let mut found: Vec<usize> = [&b"break"[..], b"continue", b"return"].iter().flat_map(|word| words(m, word, from, to)).collect();
    found.sort_unstable();
    found
}

/// Whether a `break` or a `continue` in `m[from..to]` goes past `to` and on to another turn of the loop `turn`.
fn skips_to_next_turn(m: &[u8], all: &[Callable], (from, to): Span, turn: &Loop) -> bool {
    let goes_past = |jump: usize| !is_word(m, jump, b"return") && jump_target(m, jump).is_none_or(|(_, close)| close > to);
    jumps(m, (from, to)).into_iter().any(|jump| goes_past(jump) && jumps_to_next_turn(m, all, jump, turn))
}

/// Whether the loop `turn` can start another turn after the `break`, the `continue` or the `return` at `jump` in it.
fn jumps_to_next_turn(m: &[u8], all: &[Callable], jump: usize, turn: &Loop) -> bool {
    if is_word(m, jump, b"return") {
        // A `return` in a closure ends only the closure.
        let closure = closure_around(m, all, jump).filter(|(span, _)| span.0 > turn.open);
        return closure.is_some_and(|(span, _)| has_next_turn(m, all, span.1 + 1, turn));
    }
    let Some((open, close)) = jump_target(m, jump) else { return true };
    let goes_on = is_word(m, jump, b"continue");
    if open > turn.open {
        return goes_on && skips_to_next_turn(m, all, (open + 1, close), turn) || has_next_turn(m, all, close + 1, turn);
    }
    open == turn.open && goes_on
}

/// The `{` of each block around `at` that does not hold `pos`, the inner one first.
fn blocks_without(m: &[u8], at: usize, pos: usize) -> impl Iterator<Item = usize> + '_ {
    let holds = move |open: usize| open < pos && matching(m, open).is_none_or(|close| pos < close);
    std::iter::successors(enclosing_brace(m, at), move |&open| enclosing_brace(m, open)).take_while(move |&open| !holds(open))
}

/// The conditions, the `match`es and the loops around `at` that do not hold `pos`, so that the code at `at` can be left
/// out on the way to `pos`. Each goes from its keyword to the `{` of the block, and the one of an `else` from its `if`. A
/// block in an operand after `&&` or `||` counts too. A `for` over a list that is written there (`for key in ["size"]`)
/// runs its block, unless the list [`can_have_no_turn`].
pub(super) fn conditions(m: &[u8], at: usize, pos: usize) -> impl Iterator<Item = Span> + '_ {
    blocks_without(m, at, pos).filter_map(move |open| {
        let from = block_expression(m, open).map_or(open, |(from, _)| from);
        let can_skip = [&b"if"[..], b"match", b"while"].iter().any(|word| is_word(m, from, word))
            || is_word(m, from, b"for") && can_have_no_turn(m, (from, open))
            // `let Some(a) = b else { … }`
            || ends_with_word(m[..open].trim_ascii_end(), "else")
            || is_short_circuited(m, from);
        can_skip.then_some((from, open))
    })
}

/// The `[` of the list that the `for` at `from` with its `{` at `open` goes through, when the list is written there.
fn written_items(m: &[u8], (from, open): Span) -> Option<usize> {
    let list = words(m, b"in", from, open).first().map(|&at| skip_ws(m, at + "in".len()))?;
    let list = if m.get(list) == Some(&b'&') { skip_ws(m, list + 1) } else { list };
    (m.get(list) == Some(&b'[')).then_some(list)
}

/// Whether the `for` at `from` with its `{` at `open` can go through no item: a list that is not written there, `[]`,
/// `[0; COUNT]`, a part of a list, or a list whose iterator can leave out items, as `take(0)` does.
fn can_have_no_turn(m: &[u8], (from, open): Span) -> bool {
    let Some(list) = written_items(m, (from, open)) else { return true };
    let Some(close) = matching(m, list) else { return true };
    let count = (list + 1..close).rfind(|&at| m[at] == b';' && enclosing_open(m, at) == Some(list)).map(|at| &m[at + 1..close]);
    let above_zero = |count: &[u8]| std::str::from_utf8(count.trim_ascii()).ok().and_then(int_literal).is_some_and(|count| count > 0);
    let has_items = count.map_or(!m[list + 1..close].trim_ascii().is_empty(), above_zero);
    let after = m[close + 1..open].trim_ascii();
    let around = enclosing_open(m, list);
    let mut calls = calls_at(m, close + 1, open).into_iter().filter(|&(at, ..)| enclosing_open(m, at) == around);
    let gives_one = |at: usize, name: &str| {
        let takes_one = || matches!(arguments(m, at)[..], [(from, to)] if above_zero(&m[from..to]));
        IN_ORDER.contains(&name) || matches!(name, "chain" | "iter_mut" | "map" | "rev") || name == "take" && takes_one()
    };
    !has_items || !(after.is_empty() || after.starts_with(b".")) || calls.any(|(at, name, _)| !gives_one(at, &name))
}

/// Whether an operand before the expression at `from` can leave it out: `known && { … }` and `known || check({ … })`. A
/// `||` without an operand before it opens a closure.
fn is_short_circuited(m: &[u8], from: usize) -> bool {
    let mut at = from;
    while at > 0 {
        at -= 1;
        match m[at] {
            // Over a group, and from an argument or an entry to what is before its bracket.
            b')' | b']' | b',' => match enclosing_open(m, at).filter(|&open| m[open] != b'{') {
                Some(open) => at = open,
                None => return false,
            },
            // Over a block that is an operand, as the first one of `known && { a } == { b }`, and not over a statement.
            b'}' => match enclosing_open(m, at).map(|open| braced_start(m, open)).filter(|&start| !starts_statement(&m[..start])) {
                Some(start) => at = start,
                None => return false,
            },
            b';' | b'{' => return false,
            b'&' | b'|' if m[..at].last() == Some(&m[at]) => {
                at -= 1;
                if ends_operand(&m[..at]) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether the code after `head` starts a statement or the body of a `match` arm.
fn starts_statement(head: &[u8]) -> bool {
    let head = head.trim_ascii_end();
    head.ends_with(b"=>") || head.last().is_none_or(|c| matches!(c, b';' | b'{' | b'}'))
}

/// Whether `head` ends with an operand, and not with an operator, an open bracket or a keyword such as `move`.
fn ends_operand(head: &[u8]) -> bool {
    let head = head.trim_ascii_end();
    let ends = |&c: &u8| name_byte(c) || matches!(c, b')' | b']' | b'}' | b'?' | b'"' | b'\'');
    head.last().is_some_and(ends) && !ends_with_keyword(head, &["async", "break", "else", "if", "in", "match", "move", "return", "while"])
}

/// Whether the code at `at` runs each time that the code goes on to `pos` after it: no condition, closure, jump or loop
/// without a turn leaves it out.
pub(super) fn always_runs(m: &[u8], all: &[Callable], at: usize, pos: usize) -> bool {
    // A jump out of a loop that ends before `at` goes on to it.
    let skips = |jump: usize| jump_target(m, jump).is_some_and(|(_, close)| at < close && close < pos);
    let jumps = |open: usize| [&b"break"[..], b"continue"].iter().any(|word| words(m, word, open, at).into_iter().any(skips));
    closure_around(m, all, at).is_none_or(|(span, _)| span.0 <= pos && pos <= span.1)
        && conditions(m, at, pos).next().is_none()
        && !blocks_without(m, at, pos).last().is_some_and(jumps)
}

/// The innermost closure around `at`: its text, and its index in `all` when a `let` names it.
pub(super) fn closure_around(m: &[u8], all: &[Callable], at: usize) -> Option<(Span, Option<usize>)> {
    let named = || holder(all, at).filter(|&own| all[own].scope.is_some()).map(|own| (all[own].span, Some(own)));
    unnamed(m, all, at).map(|span| (span, None)).or_else(named)
}

/// Whether the assignment at `at` can change the value that its local has at `pos`: not one in a `move` closure, which
/// changes a copy, or in a closure that does not run before `pos`.
fn changes(m: &[u8], all: &[Callable], at: usize, pos: usize) -> bool {
    let has_copy = |(span, own): (Span, Option<usize>)| {
        let start = own.and_then(|_| plain_let(m, span.0)).map_or(span.0, |(_, value)| value.0);
        m[start..].starts_with(b"move") && !m.get(start + "move".len()).copied().is_some_and(is_ident)
    };
    let around = std::iter::successors(closure_around(m, all, at), |(span, _)| closure_around(m, all, span.0));
    !around.take_while(|(span, _)| !(span.0 <= pos && pos <= span.1)).any(has_copy) && can_run(m, all, at, pos, &mut BTreeSet::new())
}

/// Whether the code at `at` can run before `pos`. A closure around it that does not hold `pos` runs, unless all that its
/// scope does with it is to drop it: a use after `pos` can come before it in the next turn of a loop. `idle` has the start of each closure that was found not to run.
pub(super) fn can_run(m: &[u8], all: &[Callable], at: usize, pos: usize, idle: &mut BTreeSet<usize>) -> bool {
    is_run(m, all, at, (pos, true), idle, &|_| true)
}

/// [`can_run`] by a use that `counts` of each closure on the way: it gets the span of a closure without a name, or of the
/// name where the code uses a closure that has one.
pub(super) fn can_run_by(m: &[u8], all: &[Callable], at: usize, pos: usize, counts: &dyn Fn(Span) -> bool) -> bool {
    is_run(m, all, at, (pos, true), &mut BTreeSet::new(), counts)
}

/// Whether the code at `at` runs before `pos`, which comes after it. Unlike for [`can_run`], the name of a closure around
/// `at` has to be used between the two.
pub(super) fn runs_before(m: &[u8], all: &[Callable], at: usize, pos: usize) -> bool {
    is_run(m, all, at, (pos, false), &mut BTreeSet::new(), &|_| true)
}

/// [`can_run_by`] with `later` set, and [`runs_before`] without it. `idle` is the one of [`can_run`].
fn is_run(m: &[u8], all: &[Callable], at: usize, (pos, later): (usize, bool), idle: &mut BTreeSet<usize>, counts: &dyn Fn(Span) -> bool) -> bool {
    let Some((span, own)) = closure_around(m, all, at).filter(|(span, _)| !(span.0 <= pos && pos <= span.1)) else { return true };
    // The search ends at the first closure that runs.
    if !idle.insert(span.0) {
        return false;
    }
    let Some(own) = own else { return !is_dropped(m, all, span) && counts(span) && is_run(m, all, span.0, (pos, later), idle, counts) };
    let name = all[own].name.as_str();
    let is_use = |at: usize| {
        let head = m[..at].trim_ascii_end();
        let member = head.ends_with(b".") && !head.ends_with(b"..") || head.ends_with(b"::");
        !member && !binds(m, at) && binder(m, all, name, at).is_some_and(|(from, _)| from == span.0)
    };
    let end = all[own].scope.filter(|_| later).map_or(pos, |scope| scope.1).max(span.1);
    let is_counted = |at: usize| {
        let used = (at, at + name.len());
        is_use(at) && !is_dropped(m, all, used) && counts(used)
    };
    name != "_" && words(m, name.as_bytes(), span.1, end).into_iter().any(|at| is_counted(at) && is_run(m, all, at, (pos, later), idle, counts))
}

/// Whether the expression `m[from..to]` is what a call of the standard library's `drop` takes. A `drop` without a path is
/// another function in a file that has one of that name or uses the name for something else than a call, as an import does.
fn is_dropped(m: &[u8], all: &[Callable], (from, to): Span) -> bool {
    let called = m[..from].trim_ascii_end().strip_suffix(b"(").and_then(|head| head.trim_ascii_end().strip_suffix(b"drop"));
    let is_std = |path: &[u8]| {
        let bare = !path.last().is_some_and(|&c| is_ident(c) || matches!(c, b'.' | b':'));
        let only_calls = || words(m, b"drop", 0, m.len()).into_iter().all(|at| m.get(skip_ws(m, at + "drop".len())) == Some(&b'('));
        let library = [&b"std::mem::"[..], b"core::mem::"].into_iter().find_map(|module| path.strip_suffix(module));
        library.is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c) || c == b':'))
            || bare && only_calls() && !all.iter().any(|c| c.name == "drop" && !is_method(c))
    };
    called.is_some_and(is_std) && m.get(skip_ws(m, to)) == Some(&b')')
}

/// [`binding`] with the first value of the name, also when it gets another one before `pos`.
fn binder(m: &[u8], all: &[Callable], name: &str, pos: usize) -> Option<(usize, Option<Source>)> {
    // Only the outermost function around `pos` is read: a file can have thousands of others.
    let own = all.iter().filter(|c| c.span.0 <= pos && pos <= c.span.1).min_by_key(|c| c.span.0)?.span.0;
    let end = all.iter().filter(|c| c.span.0 == own).map(|c| c.span.1).max().unwrap_or(pos);
    let function = &m[own..=end.max(pos)];
    // A closure without a name, or a pattern of one with a name; the other parameters are in `param`.
    let unnamed = |at: &usize| !all.iter().any(|c| c.span.0 <= *at && *at <= c.body.0 && c.params.iter().any(|p| p == name));
    // The last `let`, the nearest parameter and the innermost other pattern that bind the name at `pos`.
    let bound = let_binding(&m[own..], name.as_bytes(), pos - own).map(|at| own + at);
    let param = (0..all.len())
        .filter(|&i| all[i].body.0 <= pos && pos <= all[i].body.1)
        .filter_map(|i| Some((all[i].body.0, Source::Param(i, all[i].params.iter().position(|p| p == name)?))))
        .max_by_key(|&(at, _)| at);
    let closure = closure_binding(function, name, pos - own).map(|at| own + at).filter(unnamed);
    let other = for_binding(function, name, pos - own).max(arm_binding(function, name, pos - own)).map(|at| own + at).max(closure);
    let from = bound.max(param.map(|(at, _)| at));
    if let Some(at) = other.filter(|&at| from.is_none_or(|from| at > from)) {
        return Some((at, None));
    }
    let from = from?;
    let source = if bound == Some(from) {
        plain_let(m, from).filter(|(own, _)| own == name).map(|(_, value)| Source::Let(value))
    } else {
        param.map(|(_, source)| source)
    };
    Some((from, source))
}

/// Where the place whose name ends at `end` ends, after its fields and entries: `pair.0[i]`, `pair /* one */ .0`.
pub(super) fn place_end(m: &[u8], mut end: usize) -> usize {
    loop {
        let next = skip_ws(m, end);
        end = match m.get(next) {
            Some(b'[') => match matching(m, next) {
                Some(close) => close + 1,
                None => return end,
            },
            Some(b'.') => {
                let field = skip_ws(m, next + 1);
                match m[field..].iter().take_while(|&&c| is_ident(c)).count() {
                    0 => return end,
                    len => field + len,
                }
            }
            _ => return end,
        };
    }
}

/// The `=` of the assignment whose pattern gives the place a new value: `(id, other) = …`, `[_, (id, _)] = …`,
/// `Pair { id, .. } = …`. `None` for a `let`, and for a name in an index or an argument (`ids[id] = …`).
pub(super) fn destructured(m: &[u8], (mut from, mut to): Span) -> Option<usize> {
    loop {
        let head = m[..from].trim_ascii_end();
        let head = head.strip_suffix(b"*").map_or(head, <[u8]>::trim_ascii_end);
        let entry = matches!(head.last(), Some(b'(' | b'[' | b'{' | b',' | b':')) && matches!(m.get(skip_ws(m, to)), Some(b',' | b')' | b']' | b'}'));
        let open = enclosing_open(m, from).filter(|_| entry)?;
        let before = m[..open].trim_ascii_end();
        let name = before.len() - before.iter().rev().take_while(|&&c| is_ident(c)).count();
        from = if name == before.len() {
            // `ids[0][id]`, `of::<T>(id)`, `vec![id]` and a block.
            let value = matches!(before.last(), Some(b')' | b']' | b'!' | b'?')) || before.ends_with(b">") && !before.ends_with(b"=>");
            if value || m[open] == b'{' {
                return None;
            }
            open
        } else if before[name].is_ascii_uppercase() && m[open] != b'[' {
            path_start(m, name)
        } else {
            return None;
        };
        to = matching(m, open)? + 1;
        let equals = skip_ws(m, to);
        if is_assignment(m, equals) {
            let head = m[..from].trim_ascii_end();
            return (head.ends_with(b"=>") || matches!(head.last(), Some(b';' | b'{' | b'}'))).then_some(equals);
        }
    }
}

/// The names in `m[from..to]` that can be locals: not a field, a method, a function that is called,
/// a part of a path or a field label.
pub(super) fn locals(m: &[u8], (from, to): Span) -> Vec<(usize, String)> {
    let mut found = vec![];
    let mut at = from;
    while at < to {
        if !is_ident(m[at]) {
            at += 1;
            continue;
        }
        let end = at + m[at..to].iter().take_while(|&&c| is_ident(c)).count();
        let (head, next) = (m[..at].trim_ascii_end(), skip_ws(m, end));
        let member = head.ends_with(b"::") || head.ends_with(b".") && !head.ends_with(b"..");
        let after = &m[next.min(to)..to];
        let label = after.starts_with(b":") && !after.starts_with(b"::");
        let called = after.starts_with(b"(") || after.starts_with(b"!") && !after.starts_with(b"!=") || after.starts_with(b"::");
        let name = !m[at].is_ascii_digit() && !m[at].is_ascii_uppercase() && !KEYWORDS.iter().any(|word| word.as_bytes() == &m[at..end]);
        if name && !member && !label && !called {
            found.push((at, String::from_utf8_lossy(&m[at..end]).into_owned()));
        }
        at = end;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::{File, mask};
    use super::{
        Source, arguments, callables, called, calls_of, holder, locals, path_before, receiver, source, type_name, type_path, value_of, whole_call,
    };

    const SRC: &str = "fn helper(first: u8, key: &str) {\n    use_it(key);\n}\n\
         fn test() {\n    let own = \"a\";\n    let make = move |key: &str| place(key);\n    make(own);\n    \
         for each in list() {\n        helper(1, each);\n    }\n    let mut last = own;\n    last = other();\n    helper(2, last);\n}\n";

    #[test]
    fn a_name_leads_to_its_let_or_to_the_parameter_of_the_nearest_function() {
        let m = mask(SRC);
        let all = callables(&m);
        let at = |text: &str| SRC.find(text).unwrap() + text.len();
        assert_eq!(all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["helper", "test", "make"]);
        assert_eq!(source(&m, &all, "key", at("use_it(")), Some(Source::Param(0, 1)));
        assert_eq!(source(&m, &all, "key", at("place(")), Some(Source::Param(2, 0)));
        let Some(Source::Let((from, to))) = source(&m, &all, "own", at("make(")) else { panic!("no let") };
        assert_eq!(&SRC[from..to], "\"a\"");
        assert_eq!(source(&m, &all, "each", at("helper(1, ")), None, "a loop binds it");
        assert_eq!(source(&m, &all, "last", at("helper(2, ")), None, "it gets another value");
        assert_eq!(holder(&all, at("place(")), Some(2));
        assert_eq!(holder(&all, at("helper(1, ")), Some(1));
        let calls: Vec<_> = calls_of(&File::new("src/tests.rs", SRC), &all, 0).into_iter().map(|(_, args)| args.len()).collect();
        assert_eq!(calls, [2, 2]);
    }

    #[test]
    fn a_name_that_gets_another_value_leads_to_none() {
        for (set, found) in [
            ("other = \"b\";", Some(Source::Param(0, 0))),
            ("id = \"b\";", None),
            ("if first { id = \"b\"; }", None),
            ("match first { true => id = \"b\", false => {} }", None),
            // Another local of the name gets the value.
            ("match Some(\"c\") { Some(mut id) => id = \"b\", None => {} }", Some(Source::Param(0, 0))),
            ("{ let mut id = \"c\"; id = \"b\"; }", Some(Source::Param(0, 0))),
            // A pattern on the left of an assignment, and an index or an argument there.
            ("(id, other) = (\"b\", id);", None),
            ("[_, (id, _)] = [one, two];", None),
            ("Pair { name: id, .. } = two;", None),
            ("(ids[id], other) = (1, 2);", Some(Source::Param(0, 0))),
            ("(of(id).name, other) = (1, 2);", Some(Source::Param(0, 0))),
            ("Pair { id: other, .. } = two;", Some(Source::Param(0, 0))),
        ] {
            let src = format!("fn run(mut id: &str, first: bool) {{\n    {set}\n    use_it(id);\n}}\n");
            let m = mask(&src);
            let at = src.find("use_it(").unwrap() + "use_it(".len();
            assert_eq!(source(&m, &callables(&m), "id", at), found, "{set}");
        }
    }

    #[test]
    fn an_assignment_in_the_value_of_a_let_is_one_to_the_older_local() {
        let src = "fn run(mut id: &str) {\n    let mut id = { id = \"b\"; \"c\" };\n    use_it(id);\n}\n";
        let m = mask(src);
        let at = src.find("use_it(").unwrap() + "use_it(".len();
        let Some(Source::Let((from, to))) = source(&m, &callables(&m), "id", at) else { panic!("no let") };
        assert_eq!(&src[from..to], "{ id = \"b\"; \"c\" }");
    }

    /// Four functions `seed`, one of them in an `impl`, and a closure of that name.
    #[test]
    fn a_call_runs_the_function_that_its_module_and_imports_lead_to() {
        let src = "fn seed() {}\nmod a {\n    pub fn seed() {}\n    fn t() {\n        seed();\n        super::seed();\n    }\n}\n\
             mod b {\n    use super::*;\n    fn t() {\n        seed();\n        a::seed();\n    }\n}\n\
             mod c {\n    use super::a::seed;\n    fn t() {\n        seed();\n    }\n}\n\
             mod d {\n    use crate::far::seed;\n    fn t() {\n        seed();\n    }\n}\n\
             impl Kit {\n    fn seed() {}\n    fn t() {\n        seed();\n    }\n}\n\
             fn t() {\n    fn seed() {}\n    seed();\n    {\n        let seed = |n: u8| n;\n        seed(1);\n    }\n    \
             b::seed();\n    list::<u8>().seed();\n    Kit::seed();\n    Case::seed();\n}\n\
             impl<T: Copy> Case for self::Kit<T> {\n    fn u() {\n        Self::seed();\n    }\n}\n\
             impl Case {\n    fn u() {\n        Self::seed();\n    }\n}\nmod e {\n    use super::Kit;\n    fn t() {\n        Kit::seed();\n    }\n}\n";
        let file = File::new("src/tests.rs", src);
        let all = callables(&file.m);
        let calls = |i: usize| calls_of(&file, &all, i).into_iter().map(|(at, _)| file.lines.of(at)).collect::<Vec<_>>();
        let of = |line: usize| all.iter().position(|c| c.name == "seed" && file.lines.of(c.span.0) == line).unwrap();
        assert_eq!(calls(of(1)), [6, 12, 31, 41], "the one of the file");
        assert_eq!(calls(of(3)), [5, 13, 19], "the one of `a`");
        assert_eq!(calls(of(29)), [43, 48, 59], "the one of the `impl` needs the name of its type");
        assert_eq!(calls(of(35)), [36], "the one in the function");
        assert_eq!(calls(of(38)), [39], "the closure");
    }

    #[test]
    fn the_only_function_of_a_name_is_not_run_by_a_path_to_another_one() {
        let lines = |src: &str| {
            let file = File::new("src/kit.rs", src);
            let all = callables(&file.m);
            calls_of(&file, &all, 0).into_iter().map(|(at, _)| file.lines.of(at)).collect::<Vec<_>>()
        };
        let free = "fn make() {}\nuse crate::far;\nmod t {\n    use super::super::*;\n    fn t() {\n        make();\n        super::make();\n        \
             kit::make();\n        make_a::make();\n        Kit::make();\n        super::far::make();\n        crate::kit::make();\n    }\n}\n";
        assert_eq!(lines(free), [6, 7, 8, 12]);
        let of_type = "impl Case for Kit {\n    fn make() {}\n}\nfn t() {\n    Kit::make();\n    <Kit as Case>::make();\n    make_a::make();\n    Other::make();\n}\n";
        assert_eq!(lines(of_type), [5, 6]);
        let renamed = "use kit::Kit as Tool;\ntype Thing = Kit;\nimpl Case for Kit {\n    fn make() {}\n}\nfn t<T: Case>() {\n    T::make();\n    Tool::make();\n    \
             Thing::make();\n    Other::make();\n}\n";
        assert_eq!(lines(renamed), [7, 8, 9]);
        assert_eq!(lines("trait Case {\n    fn make() {}\n}\nfn t<T: Case>() {\n    T::make();\n}\n"), [5]);
    }

    /// `seed` is the only function of its name, and `put` the only closure.
    #[test]
    fn a_local_or_an_import_of_the_name_comes_before_the_callable() {
        let calls = |src: &str, name: &str| {
            let file = File::new("src/kit.rs", src);
            let all = callables(&file.m);
            let own = all.iter().position(|c| c.name == name).unwrap();
            calls_of(&file, &all, own).into_iter().map(|(at, _)| file.lines.of(at)).collect::<Vec<_>>()
        };
        let put = |between: &str| calls(&format!("fn t() {{\n    let put = |n: u8| n;\n    {between}\n    put(1);\n}}\n"), "put");
        for (between, own) in [
            ("", true),
            ("let put = &put;", true),
            ("other(put);", true),
            ("let put = noop;", false),
            ("let put = Rc::new(put);", true),
            ("let put = put.clone();", true),
            ("let put = kit::noop;", false),
            ("let put = |n: u8| n + 1;", false),
            ("let (put, n) = noop();", false),
            ("use far::put;", true),
        ] {
            assert_eq!(put(between), if own { vec![4] } else { vec![] }, "{between}");
        }
        // An item of an inner block comes before a local of an outer one, also when it is written later.
        for (between, lines) in [
            ("{ use far::put; put(1); }", vec![4]),
            ("{ put(1); use far::{grow, list as put}; }", vec![4]),
            // The first callable `put` is the function here.
            ("{ fn put(n: u8) {} put(1); }", vec![3]),
            ("{ use far::put as other; put(1); }", vec![3, 4]),
            ("{ use far::put; let put = |n: u8| n + 1; put(1); }", vec![4]),
            ("{ { use far::put; } put(1); }", vec![3, 4]),
        ] {
            let src = format!("fn t() {{\n    let put = |n: u8| n;\n    {between}\n    put(1);\n}}\n");
            assert_eq!(calls(&src, "put"), lines, "{between}");
        }
        for pattern in ["let (seed, _) = (noop, ());", "let Some(seed) = found() else { return };", "let seed: fn() = noop;"] {
            assert_eq!(calls(&format!("fn seed() {{}}\nfn t() {{\n    seed();\n    {pattern}\n    seed();\n}}\n"), "seed"), [3], "{pattern}");
        }
        let seed =
            "fn seed() {}\nfn t(n: u8) {\n    seed();\n}\nfn u(seed: fn()) {\n    seed();\n}\nfn v() {\n    let seed = noop;\n    seed();\n}\n";
        assert_eq!(calls(seed, "seed"), [3]);
        let nested = "fn seed() {}\nfn t(n: u8) {\n    let seed = 7;\n    fn put() {\n        seed();\n    }\n}\nfn u() {\n    let seed = far::seed;\n    seed();\n}\n";
        assert_eq!(calls(nested, "seed"), [5], "a function in a function does not see its locals");
        assert_eq!(calls(&nested.replace("far::seed", "self::seed"), "seed"), [5, 10], "a path to the function");
        let module = |import: &str| calls(&format!("fn seed() {{}}\nmod t {{\n    {import}\n    fn t() {{\n        seed();\n    }}\n}}\n"), "seed");
        for (import, own) in [
            ("use super::*;", true),
            ("use super::seed;", true),
            ("use crate::kit::seed;", true),
            ("use crate::seed;", true),
            ("use far::*;", true),
            ("use crate::far::{list, seed};", false),
            ("use far::seed;", false),
            ("use far::grow as seed;", false),
        ] {
            assert_eq!(module(import), if own { vec![5] } else { vec![] }, "{import}");
        }
        assert_eq!(calls("fn seed() {}\nfn t() {\n    use far::seed;\n    seed();\n}\nfn u() {\n    seed();\n}\n", "seed"), [7]);
    }

    /// No callable of the file has the name `make`.
    #[test]
    fn a_local_that_renames_a_function_leads_to_it() {
        for (rename, found) in [("let make = destination;", true), ("let mut make = &destination;", true), ("let make = far;", false), ("", false)] {
            let src = format!("fn destination() {{}}\nfn t() {{\n    {rename}\n    make();\n}}\n");
            let file = File::new("src/kit.rs", &src);
            let all = callables(&file.m);
            let at = src.find("make();").unwrap();
            assert_eq!(called(&file, &all, "make", at), if found { vec![0] } else { vec![] }, "{rename}");
        }
    }

    #[test]
    fn a_call_through_a_local_that_renames_the_callable_is_one_of_its_calls() {
        let calls = |body: &str| {
            let src = format!("fn check(id: u64) {{}}\nfn t() {{\n{body}\n}}\nfn u() {{\n    run(910);\n}}\n");
            let file = File::new("src/kit.rs", &src);
            let all = callables(&file.m);
            let given = calls_of(&file, &all, 0).into_iter().flat_map(|(_, args)| args);
            given.map(|(from, to)| src[from..to].to_owned()).collect::<Vec<_>>()
        };
        for (body, given) in [
            ("let run = check;\nrun(900);", vec!["900"]),
            ("let run: fn(u64) = &self::check;\nrun(900);\ncheck(901);", vec!["900", "901"]),
            ("let run = check;\nlet again = run;\nagain(900);", vec!["900"]),
            ("let run = check;\nlet run = other;\nrun(900);", vec![]),
            ("let run = other(check);\nrun(900);", vec![]),
            ("let run = far::other;\nrun(900);", vec![]),
        ] {
            assert_eq!(calls(body), given, "{body}");
        }
        let src = "fn t() {\n    let put = |n: u8| n;\n    let kept = &put;\n    kept(1);\n}\n";
        let file = File::new("src/kit.rs", src);
        let all = callables(&file.m);
        let put = all.iter().position(|c| c.name == "put").unwrap();
        assert_eq!(calls_of(&file, &all, put).into_iter().map(|(at, _)| file.lines.of(at)).collect::<Vec<_>>(), [4], "a closure");
    }

    #[test]
    fn a_call_with_generic_arguments_keeps_its_arguments() {
        let m = b"file::<u8>(1, two) file :: < Vec<(u8, u8)> > (1) file::other(1) file!(1)";
        let given = |at: usize| arguments(m, at).len();
        assert_eq!([given(0), given(19), given(49), given(64)], [2, 1, 0, 0]);
    }

    #[test]
    fn a_whole_call_is_one_function_and_nothing_around_it() {
        for (text, name) in [
            ("&a::b::read(c, d(1))", Some("read")),
            (" read::<u8>( ) ", Some("read")),
            ("read(1) + 1", None),
            ("s.read(1)", None),
            ("made().read(1)", None),
            ("read!(1)", None),
            ("read", None),
        ] {
            let found = whole_call(text.as_bytes(), (0, text.len()));
            assert_eq!(found, name.map(|name| (text.find(name).unwrap(), name.to_owned())), "{text}");
        }
    }

    #[test]
    fn a_receiver_is_the_whole_chain_before_the_method() {
        for (text, from) in [
            ("assert!(!one.contains()", "one"),
            ("return a::b(c, d)[0]?.contains()", "a::b(c, d)[0]?"),
            ("EmbeddedFile { data:native.to_vec().contains() }", "native.to_vec()"),
            ("= app\n    .panel(1)\n    .contains()", "app\n    .panel(1)"),
            ("!vec![a].contains()", "vec![a]"),
            ("!(a).contains()", "(a)"),
            ("= r#type.größe.contains()", "r#type.größe"),
            // The start of a range.
            ("for i in 0..a.rows().contains()", "a.rows()"),
            ("= a .. b\n    .contains()", "b"),
            ("= a..contains()", ""),
        ] {
            let (start, end) = receiver(text.as_bytes(), text.find("contains").unwrap());
            assert_eq!(&text[start..end], from, "{text}");
        }
    }

    #[test]
    fn a_receiver_can_end_with_a_block() {
        for (text, from) in [
            ("= { a(); b }.contains()", "{ a(); b }"),
            ("return { a }?.b().contains()", "{ a }?.b()"),
            ("|a| { b }\n    .contains()", "{ b }"),
            ("= if a { b } else if (c) == d { e } else { f }.contains()", "if a { b } else if (c) == d { e } else { f }"),
            ("= if match a { B => c, _ => d } { e } else { f }.contains()", "if match a { B => c, _ => d } { e } else { f }"),
            ("match a { B => c, _ => { d } }\n.contains()", "match a { B => c, _ => { d } }"),
            ("match a { B if c => D { d }.contains() }", "D { d }"),
            ("= for a in b { c }.contains()", "for a in b { c }"),
            ("= while let Some(a) = b { c }.contains()", "while let Some(a) = b { c }"),
            ("= loop { break a; }.contains()", "loop { break a; }"),
            ("!unsafe { a }.contains()", "unsafe { a }"),
            ("= async move { a }.await.contains()", "async move { a }.await"),
            ("const A: u8 = { b }.contains()", "{ b }"),
            ("== a::Kit { b }.contains()", "a::Kit { b }"),
            ("(json! { a }.contains())", "json! { a }"),
            // Statements before the one with the method.
            ("if a { b } { c }.contains()", "{ c }"),
            ("if a { b }\nc.contains()", "c"),
        ] {
            let (start, end) = receiver(text.as_bytes(), text.find("contains").unwrap());
            assert_eq!(&text[start..end], from, "{text}");
        }
        assert_eq!(receiver(b"if a { b }\ncontains()", 11), (11, 11), "a function after a block");
    }

    #[test]
    fn the_value_of_a_callable_is_its_only_expression() {
        for (src, value) in [
            ("fn t() {\n    let n = |s: &str| s.len() + 1;\n}\n", Some("s.len() + 1")),
            ("fn t() {\n    let n = |s: &str| { s.len() };\n}\n", Some("s.len()")),
            ("fn t() {\n    let n = |s: &str| -> usize { s.len() };\n}\n", Some("s.len()")),
            ("fn t() {\n    let n = |s: &str| { s.show(); s.len() };\n}\n", None),
        ] {
            let m = mask(src);
            let all = callables(&m);
            let own = all.iter().find(|c| c.name == "n").unwrap();
            assert_eq!(value_of(&m, own).map(|(from, to)| src[from..to].trim()), value, "{src}");
        }
        let src = "fn n(s: &str) -> usize {\n    s.len()\n}\n";
        let m = mask(src);
        assert_eq!(value_of(&m, &callables(&m)[0]).map(|(from, to)| src[from..to].trim()), Some("s.len()"));
    }

    #[test]
    fn a_closure_without_a_name_hides_an_outer_local() {
        let src = "fn test() {\n    let key = \"k\";\n    use_it(key);\n    list.for_each(|key| place(key));\n    after(key);\n}\n";
        let m = mask(src);
        let all = callables(&m);
        let at = |text: &str| src.find(text).unwrap() + text.len();
        assert!(matches!(source(&m, &all, "key", at("use_it(")), Some(Source::Let(_))));
        assert_eq!(source(&m, &all, "key", at("place(")), None);
        assert!(matches!(source(&m, &all, "key", at("after(")), Some(Source::Let(_))));
        for pattern in ["(key, n): (&str, u8)", "&key"] {
            let src = format!("fn test() {{\n    let key = \"k\";\n    let place = |{pattern}| prime(key);\n    place(other);\n}}\n");
            let m = mask(&src);
            assert_eq!(source(&m, &callables(&m), "key", src.find("prime(").unwrap() + "prime(".len()), None, "{pattern}");
        }
    }

    #[test]
    fn a_parameter_after_generic_types_keeps_its_place() {
        let src = "fn place<F: Fn(&str) -> u8>(seen: &mut HashMap<String, Node>, f: fn(u8) -> u8, mut key: &str) {\n    use_it(key);\n}\n";
        let m = mask(src);
        let at = src.find("use_it(").unwrap() + "use_it(".len();
        assert_eq!(source(&m, &callables(&m), "key", at), Some(Source::Param(0, 2)));
    }

    #[test]
    fn the_type_of_a_head_keeps_its_modules() {
        for (head, path, name) in [
            ("impl Kit ", "Kit", "Kit"),
            ("impl a::Kit<T> ", "a::Kit", "Kit"),
            ("impl a :: Kit ", "a::Kit", "Kit"),
            ("impl<T> Case for a::\n    b ::Kit<T> ", "a::b::Kit", "Kit"),
            ("impl Case for ::a::Kit ", "::a::Kit", "Kit"),
            ("impl Kit::<T> ", "Kit", "Kit"),
            ("trait Kit: Case ", "Kit", "Kit"),
            ("impl<F> Case for a::Kit<F> where F: for<'a> Fn(&'a ()) ", "a::Kit", "Kit"),
            ("impl<F: for<'a> Fn(&'a ())> Kit<F> ", "Kit", "Kit"),
            ("impl Case for Kit<for < 'a> fn(&'a ())> ", "Kit", "Kit"),
            ("trait Kit: for<'a> Case<'a> ", "Kit", "Kit"),
        ] {
            let m = format!("{head}{{}}").into_bytes();
            let span = (0, head.len());
            assert_eq!((type_path(&m, span).as_str(), type_name(&m, span).as_str()), (path, name), "{head}");
        }
    }

    #[test]
    fn the_path_before_a_name_has_no_generic_arguments() {
        for (src, start, names) in [
            ("f(NAME", 2, ""),
            ("f(a::Kind::NAME", 2, "a::Kind::"),
            ("f(a::Kind::<u8>::NAME", 2, "a::Kind::"),
            ("f(a :: Kind ::<Vec<u8>, { 1 > 0 }> :: NAME", 2, "a::Kind::"),
            ("return ::a::NAME", 7, "::a::"),
            ("<T as Kit>::NAME", 10, "::"),
            ("match Kind::NAME", 6, "Kind::"),
            ("f(a::r#mod::NAME", 2, "a::mod::"),
            ("f(r#match::NAME", 2, "match::"),
            ("-> a::r#NAME", 3, "a::"),
            ("-> r#NAME", 3, ""),
        ] {
            assert_eq!(path_before(src.as_bytes(), src.find("NAME").unwrap()), (start, names.to_owned()), "{src}");
        }
    }

    #[test]
    fn a_field_a_path_and_a_call_are_no_locals() {
        let m = b"a.b(c::d, &mut e, f(g), H { i: j, ..k }, 1u8, L)";
        let names: Vec<_> = locals(m, (0, m.len())).into_iter().map(|(_, name)| name).collect();
        assert_eq!(names, ["a", "e", "g", "j", "k"]);
    }
}
