//! Where a value in a test comes from: the `let` or the parameter behind a name, and the functions
//! and closures of a file with their calls.

use super::shared_process::{Scope, type_head};
use super::{
    File, angle_end, arm_binding, block_close, calls_at, closure_binding, closure_body_end, closure_param_patterns, closure_params_end, for_binding,
    is_assignment, is_ident, item_at, let_binding, let_pattern_end, matching, skip_turbofish, skip_ws, split_args, statement_end, words,
};

pub(super) type Span = (usize, usize);

/// Words that [`locals`] does not take for names.
const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "continue", "else", "false", "for", "if", "in", "let", "loop", "match", "move", "mut", "ref", "return", "true",
    "unsafe", "while",
];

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

/// The name that the `let` at `at` gives its whole value, and the value.
fn plain_let(m: &[u8], at: usize) -> Option<(String, Span)> {
    let equals = let_pattern_end(m, at + "let".len());
    let pattern = m.get(at + "let".len()..equals).filter(|_| m.get(equals) == Some(&b'='))?.trim_ascii();
    let pattern = pattern.strip_prefix(b"mut ").unwrap_or(pattern).trim_ascii_start();
    let name = pattern.iter().take_while(|&&c| is_ident(c)).count();
    let rest = pattern[name..].trim_ascii_start();
    let typed = rest.first() == Some(&b':') && rest.get(1) != Some(&b':');
    (name > 0 && (rest.is_empty() || typed))
        .then(|| (String::from_utf8_lossy(&pattern[..name]).into_owned(), (skip_ws(m, equals + 1), statement_end(m, equals))))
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
/// of another file, and one whose path names its module or its type.
pub(super) fn called(file: &File, all: &[Callable], name: &str, at: usize) -> Vec<usize> {
    let m = &file.m;
    let start = path_start(m, at);
    let named: Vec<usize> = (0..all.len()).filter(|&i| all[i].name == name).collect();
    let seen = |i: &usize| all[*i].scope.is_some_and(|(from, to)| start == at && from <= at && at < to);
    if let Some(nearest) = named.iter().copied().filter(seen).max_by_key(|&i| all[i].scope) {
        return vec![nearest];
    }
    let functions: Vec<usize> = named.into_iter().filter(|&i| all[i].scope.is_none()).collect();
    if functions.is_empty() || functions.len() == 1 && start == at {
        return functions;
    }
    let scope = Scope::of_functions(file, name);
    let path = format!("{}{name}", String::from_utf8_lossy(&m[start..at]));
    let led = scope.leads_to(file, &path, at);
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

/// The `Kit` of the head `impl<T> Case for a::Kit<T>`, `impl a::Kit` or `trait Kit`.
fn type_name(m: &[u8], (from, open): Span) -> String {
    let end = |word: &[u8]| words(m, word, from, open).last().map(|&at| at + word.len());
    let after = end(b"for").or_else(|| end(b"impl")).or_else(|| end(b"trait")).map_or(open, |at| skip_ws(m, at));
    let start = if m[after] == b'<' { skip_ws(m, angle_end(m, after)) } else { after };
    let path = m[start.min(open)..open].split(|&c| !is_ident(c) && c != b':').next().unwrap_or_default();
    String::from_utf8_lossy(path.rsplit(|&c| c == b':').next().unwrap_or_default()).into_owned()
}

/// Where the path that ends with the name at `at` starts: `a::b::name`.
pub(super) fn path_start(m: &[u8], at: usize) -> usize {
    at - m[..at].iter().rev().take_while(|&&c| is_ident(c) || c == b':').count()
}

/// The arguments of each call of the function or closure `callee` of `all`, with the offset of the name.
pub(super) fn calls_of(file: &File, all: &[Callable], callee: usize) -> Vec<(usize, Vec<Span>)> {
    let (m, own) = (&file.m, &all[callee].name);
    let (from, to) = all[callee].scope.unwrap_or((0, m.len()));
    calls_at(m, from, to)
        .into_iter()
        .filter(|(at, name, method)| {
            !method && name == own && !m[..*at].trim_ascii_end().ends_with(b"fn") && called(file, all, own, *at).contains(&callee)
        })
        .map(|(at, _, _)| (at, arguments(m, at)))
        .collect()
}

/// The arguments of the call whose name starts at `at`, after its generic arguments.
pub(super) fn arguments(m: &[u8], at: usize) -> Vec<Span> {
    let name = m[at..].iter().take_while(|&&c| is_ident(c) || c >= 0x80).count();
    let open = skip_turbofish(m, skip_ws(m, at + name));
    let close = matching(m, open).filter(|_| m[open] == b'(');
    close.map_or(vec![], |close| split_args(m, open + 1, close))
}

/// Where the value of `name` at `pos` comes from. `None` for a name that a loop, a `match` arm, a
/// pattern or a closure without a name binds, for one that gets another value before `pos`, and for one from outside the function.
pub(super) fn source(m: &[u8], all: &[Callable], name: &str, pos: usize) -> Option<Source> {
    // Only the outermost function around `pos` is read: a file can have thousands of others.
    let own = all.iter().filter(|c| c.span.0 <= pos && pos <= c.span.1).min_by_key(|c| c.span.0)?.span.0;
    let bound = let_binding(&m[own..], name.as_bytes(), pos - own).map(|at| own + at);
    let param = (0..all.len())
        .filter(|&i| all[i].body.0 <= pos && pos <= all[i].body.1)
        .filter_map(|i| Some((all[i].body.0, Source::Param(i, all[i].params.iter().position(|p| p == name)?))))
        .max_by_key(|&(at, _)| at);
    let end = all.iter().filter(|c| c.span.0 == own).map(|c| c.span.1).max().unwrap_or(pos);
    let function = &m[own..=end.max(pos)];
    // A closure without a name, or a pattern of one with a name; the other parameters are in `param`.
    let unnamed = |at: &usize| !all.iter().any(|c| c.span.0 <= *at && *at <= c.body.0 && c.params.iter().any(|p| p == name));
    let closure = closure_binding(function, name, pos - own).map(|at| own + at).filter(unnamed);
    let other = for_binding(function, name, pos - own).max(arm_binding(function, name, pos - own)).map(|at| own + at).max(closure);
    let from = bound.max(param.map(|(at, _)| at))?;
    let again = || {
        words(m, name.as_bytes(), from, pos).into_iter().any(|at| {
            let equals = skip_ws(m, at + name.len());
            let head = m[..at].trim_ascii_end();
            is_assignment(m, equals) && head.last().is_some_and(|c| matches!(c, b';' | b'{' | b'}')) && equals < pos
        })
    };
    if other.is_some_and(|at| at > from) || again() {
        return None;
    }
    if bound == Some(from) {
        return plain_let(m, from).filter(|(own, _)| own == name).map(|(_, value)| Source::Let(value));
    }
    param.map(|(_, source)| source)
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
    use super::{Source, arguments, callables, calls_of, holder, locals, source};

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

    #[test]
    fn a_call_with_generic_arguments_keeps_its_arguments() {
        let m = b"file::<u8>(1, two) file :: < Vec<(u8, u8)> > (1) file::other(1) file!(1)";
        let given = |at: usize| arguments(m, at).len();
        assert_eq!([given(0), given(19), given(49), given(64)], [2, 1, 0, 0]);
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
    fn a_field_a_path_and_a_call_are_no_locals() {
        let m = b"a.b(c::d, &mut e, f(g), H { i: j, ..k }, 1u8, L)";
        let names: Vec<_> = locals(m, (0, m.len())).into_iter().map(|(_, name)| name).collect();
        assert_eq!(names, ["a", "e", "g", "j", "k"]);
    }
}
