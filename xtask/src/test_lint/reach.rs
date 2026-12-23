//! The functions and closures of a file, and which of them a test runs, for the rules that follow a
//! test into the helpers of its file.

use std::collections::{HashMap, HashSet};

use super::{calls_at, closure_body_end, closure_params_end, is_ident, item_at, let_pattern_end, matching, norm, skip_ws, split_args, words};

type Span = (usize, usize);

/// A `fn`, or a closure that a `let` binds to a name.
pub(super) struct Function {
    pub name: String,
    /// The names of its parameters, without `self`; empty for a pattern.
    pub params: Vec<String>,
    /// From its first byte to the last one of its body.
    pub span: Span,
    /// Its body.
    pub body: Span,
}

/// A call by name: where the name is, and the arguments.
pub(super) struct Call {
    pub at: usize,
    pub name: String,
    pub method: bool,
    pub args: Vec<Span>,
}

pub(super) struct Functions {
    all: Vec<Function>,
    by_name: HashMap<String, Vec<usize>>,
    /// Every call of the file, in order.
    pub calls: Vec<Call>,
}

impl Functions {
    pub fn of(m: &[u8]) -> Self {
        let mut all = vec![];
        for at in words(m, b"fn", 0, m.len()) {
            let Some((name, _, open, close)) = item_at(m, at) else { continue };
            let list = (at..open).find(|&p| m[p] == b'(').and_then(|list| Some((list + 1, matching(m, list)?)));
            let name = String::from_utf8_lossy(name).into_owned();
            all.push(Function { name, params: list.map_or_else(Vec::new, |list| params(m, list)), span: (at, close), body: (open, close) });
        }
        all.extend(words(m, b"let", 0, m.len()).into_iter().filter_map(|at| closure(m, at)));
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, f) in all.iter().enumerate() {
            by_name.entry(f.name.clone()).or_default().push(i);
        }
        let calls = calls_at(m, 0, m.len()).into_iter().filter(|(_, name, _)| !name.ends_with('!')).map(|(at, name, method)| {
            // Turbofish arguments can stand between the name and the list.
            let open = m[at..].iter().position(|&c| c == b'(').map_or(m.len(), |p| at + p);
            let args = matching(m, open).map_or_else(Vec::new, |close| split_args(m, open + 1, close));
            Call { at, name, method, args }
        });
        Functions { calls: calls.collect(), all, by_name }
    }

    /// The innermost function or closure whose body holds `at`.
    pub fn around(&self, at: usize) -> Option<&Function> {
        self.all.iter().filter(|f| f.body.0 <= at && at <= f.body.1).max_by_key(|f| f.body.0)
    }

    /// The functions and closures of the file called `name`.
    pub fn named(&self, name: &str) -> impl Iterator<Item = &Function> {
        self.by_name.get(name).into_iter().flatten().map(|&i| &self.all[i])
    }

    /// The calls inside `span`.
    pub fn calls_in(&self, (from, to): Span) -> &[Call] {
        let first = self.calls.partition_point(|call| call.at < from);
        &self.calls[first..self.calls.partition_point(|call| call.at <= to).max(first)]
    }

    /// The calls of `f`, outside its own body.
    pub fn callers<'a>(&'a self, f: &'a Function) -> impl Iterator<Item = &'a Call> {
        self.calls.iter().filter(move |call| call.name == f.name && !(f.span.0..=f.span.1).contains(&call.at))
    }

    /// `body`, and the bodies of the functions of the file that it calls, itself or through another
    /// one. A name several functions have stands for each of them.
    pub fn reached(&self, body: Span) -> Vec<Span> {
        let (mut seen, mut found) = (HashSet::new(), vec![body]);
        let mut next = 0;
        while let Some(&span) = found.get(next) {
            next += 1;
            for call in self.calls_in(span) {
                for &i in self.by_name.get(&call.name).into_iter().flatten() {
                    if seen.insert(i) {
                        found.push(self.all[i].body);
                    }
                }
            }
        }
        found
    }
}

/// The names in the parameter list `m[from..to]`.
fn params(m: &[u8], (from, to): Span) -> Vec<String> {
    let names = split_args(m, from, to).into_iter().map(|(a, b)| {
        let pattern = m[a..b].split(|&c| c == b':').next().unwrap_or_default().trim_ascii();
        norm(pattern.strip_prefix(b"mut ").unwrap_or(pattern))
    });
    names.filter(|name| !["self", "&self", "&mutself", "mutself", ""].contains(&name.as_str())).collect()
}

/// The closure that the `let` at `at` binds to a plain name.
fn closure(m: &[u8], at: usize) -> Option<Function> {
    let start = skip_ws(m, at + "let".len());
    let eq = let_pattern_end(m, start);
    let pattern = m[start..eq.min(m.len())].trim_ascii();
    let name = pattern.strip_prefix(b"mut ").unwrap_or(pattern).trim_ascii();
    if m.get(eq) != Some(&b'=') || name.is_empty() || !name.iter().all(|&c| is_ident(c)) {
        return None;
    }
    let mut pipe = skip_ws(m, eq + 1);
    if m[pipe..].starts_with(b"move ") {
        pipe = skip_ws(m, pipe + "move".len());
    }
    let close = closure_params_end(m, pipe, m.len()).filter(|_| m.get(pipe) == Some(&b'|'))?;
    let end = closure_body_end(m, pipe, m.len())?;
    Some(Function { name: String::from_utf8_lossy(name).into_owned(), params: params(m, (pipe + 1, close)), span: (at, end), body: (close + 1, end) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn functions_and_closures_have_their_parameters_and_calls() {
        let src = "impl X { fn grow(&mut self, mut n: usize) { inner(n) } }\nfn inner(n: usize) {}\nfn t() {\n    let deep = move |s: &str, n| s.len() + n;\n    \
                   deep(a, 3);\n    x.grow(4);\n}\n";
        let m = src.as_bytes();
        let f = Functions::of(m);
        let named = |name: &str| f.all.iter().find(|f| f.name == name).unwrap();
        assert_eq!((&named("grow").params[..], &named("deep").params[..]), (&["n".to_owned()][..], &["s".to_owned(), "n".to_owned()][..]));
        let args = |name: &str| f.callers(named(name)).map(|c| c.args.iter().map(|&(a, b)| norm(&m[a..b])).collect::<Vec<_>>()).collect::<Vec<_>>();
        assert_eq!((args("deep"), args("grow")), (vec![vec!["a".to_owned(), "3".to_owned()]], vec![vec!["4".to_owned()]]));
        let around = |text: &str| f.around(src.find(text).unwrap()).unwrap().name.as_str();
        assert_eq!((around("s.len()"), around("x.grow"), around("inner(n)")), ("deep", "t", "grow"));
        let t = named("t").body;
        let reached: Vec<Span> = f.reached(t);
        assert_eq!(reached.len(), 4, "the test, the closure, and `grow` with the function it calls");
        assert!(reached.contains(&named("inner").body), "{reached:?}");
    }
}
