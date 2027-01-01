//! The `copied-helper` rule: a helper in test code that does what a helper in a shared test module does.
//!
//! `fn steps(s: &Session) -> usize { s.doc().unwrap().history.undo.len() }` is `calls::undo_len` under
//! another name. When the type behind such a copy changes, each copy has to change with it.
//!
//! The shared test modules are `crates/engine/src/tests/support/shared`, the crates with test helpers
//! ([`KITS`]), and the `testing.rs` files and `testing` folders in the sources of a crate. The rule compares
//! only with the functions that the file can call ([`can_call`]): the tests in the engine's sources cannot use a
//! crate that is built with the engine, because its types are others there. A shared function with a `cfg` is
//! compared only with the functions that have the same one.
//!
//! Two functions are the same when the words of their parameter types, their result and their bodies are. The
//! names of the function, its parameters and its locals do not count, and neither do line breaks, comments,
//! the path in front of a name, or the `&` and `mut` in front of a parameter and its type. A name that one of
//! the two files declares has to stand for the same item in both, and a constant or a function that both import
//! has to come from the same module ([`Meaning`]). A body needs [`MIN_WORDS`] words and [`MIN_NAMES`] names and
//! texts of its own, so `a + b` is no copy.
//!
//! The rule does not find a helper that does the same in other words, a part of a test that writes out what a
//! shared function does, or a shared module that is written inside another file. It does not read the files that
//! the engine and its test crates both include, which can call neither side, or the `cfg` of a `mod` line that
//! loads a shared module.
//!
//! [`LIST`] holds the copies that are older than the rule, one line for each file and function. A change can
//! only take lines away: a line counts for a copy when the base has it too. [`gone`] fails when a change removes a
//! copy and leaves its line, and when it adds a line that names no copy.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::counted_rows::impl_head;
use super::flow::Span;
use super::loops::test_only;
use super::missing_field::import_of;
use super::missing_param::imports_at;
use super::undeclared_read::Manifests;
use super::{
    CfgSpan, ENGINE_TEST_SUPPORT, File, Hit, MAX_FILE, Rule, TESTKITS, base_blob_sizes, base_texts, cfg_spans, cfgs_at, crate_of, guard_arg_count,
    in_regions, inline_modules, item_at, mask, matching, name_at, opens_angle, parallel, read_all, read_git_blob_verbatim, read_small, skip_ws,
    words,
};

/// The copies that are older than the rule.
pub(super) const LIST: &str = "xtask/src/test_lint/copied_helpers.txt";

/// The files that the engine's own tests and [`ENGINE_TEST_SUPPORT`] both include.
const INCLUDED: &str = "crates/engine/src/tests/support/shared/";

/// The files that the engine and its test crates include.
const SUPPORT: &str = "crates/engine/src/tests/support/";

/// The crates with test helpers, and the crates that hand each one's functions on.
const KITS: &[(&str, &[&str])] =
    &[(ENGINE_TEST_SUPPORT, &[ENGINE_TEST_SUPPORT]), (TESTKITS[0], &[TESTKITS[0]]), (TESTKITS[1], &[TESTKITS[0], TESTKITS[1]])];

/// The fewest words of a body that counts, and the fewest different names, numbers and texts in it that are not
/// its own parameters and locals.
const MIN_WORDS: usize = 12;
const MIN_NAMES: usize = 4;

/// The most bytes of a body that is compared.
const MAX_BODY: usize = 4000;

/// The words that are no names.
const KEYWORDS: &[&str] = &[
    "_", "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in",
    "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true", "type", "unsafe",
    "use", "where", "while",
];

/// The types that start with a small letter.
const PRIMITIVES: &[&str] =
    &["bool", "char", "f32", "f64", "i128", "i16", "i32", "i64", "i8", "isize", "str", "u128", "u16", "u32", "u64", "u8", "usize"];

/// A source and its masked text.
#[derive(Clone, Copy)]
struct Code<'a> {
    src: &'a [u8],
    m: &'a [u8],
}

/// A function in a shared test module.
#[derive(Clone)]
struct Helper {
    path: String,
    /// The name with the modules in front of it that a caller writes.
    name: String,
    meaning: Meaning,
    /// Whether it is `pub`, and not `pub(crate)` or the like.
    open: bool,
    /// The predicates of the `cfg` attributes around it ([`gates`]).
    gates: Vec<String>,
}

/// The functions of the shared test modules by their [`Form::text`], and the copies that are left out.
#[derive(Clone, Default)]
pub struct Shared {
    helpers: HashMap<String, Vec<Helper>>,
    listed: HashSet<Listed>,
}

/// A line of [`LIST`]: a file, and a function with the inline modules that it is in.
type Listed = (String, String);

impl Shared {
    /// The shared functions in `files`, which can hold other files too.
    fn of(files: &[(String, String)]) -> Shared {
        let mut shared = Shared::default();
        for (path, src) in files.iter().filter(|(path, _)| is_shared(path)) {
            let m = mask(src);
            let code = Code { src: src.as_bytes(), m: &m };
            let spans = cfg_spans(&m, code.src);
            for function in functions(code) {
                let Some(open) = visibility(&m, function.at) else { continue };
                let Some(form) = form(code, &function).filter(|_| impl_head(&m, function.at).is_none()) else { continue };
                let helper = Helper {
                    path: path.clone(),
                    name: call_name(path, &m, &function),
                    meaning: meaning(code, &function, &form),
                    open,
                    gates: gates(&spans, function.at),
                };
                shared.helpers.entry(form.text).or_default().push(helper);
            }
        }
        shared
    }

    /// The shared functions of the work tree, and the copies in the list. With a `base`, only those that the list
    /// has there too.
    pub(super) fn read(root: &Path, files: &[String], base: Option<&str>) -> Result<Shared, String> {
        let homes: Vec<String> = files.iter().filter(|path| is_shared(path)).cloned().collect();
        let mut shared = Shared::of(&read_all(root, &homes)?);
        shared.listed = list(&read_small(root, LIST).unwrap_or_default())?.into_iter().collect();
        if let Some(base) = base {
            let before = read_git_blob_verbatim(root, base, LIST, MAX_FILE).unwrap_or_default();
            let before: HashSet<Listed> = list(&before)?.into_iter().collect();
            shared.listed.retain(|line| before.contains(line));
        }
        Ok(shared)
    }

    /// The same functions with no list.
    pub(super) fn without_list(&self) -> Shared {
        Shared { helpers: self.helpers.clone(), listed: HashSet::new() }
    }

    /// The functions of a file that do what a shared function does that the file can call.
    fn copies(&self, path: &str, code: Code, manifests: &Manifests) -> Vec<(Function, &Helper)> {
        if self.helpers.is_empty() || is_shared(path) || path.starts_with(SUPPORT) {
            return vec![];
        }
        let found = functions(code).into_iter().filter_map(|function| {
            let helper = self.twin(path, code, &function, manifests)?;
            Some((function, helper))
        });
        found.collect()
    }

    /// The shared function that does what `function` does and that the file at `path` can call.
    fn twin(&self, path: &str, code: Code, function: &Function, manifests: &Manifests) -> Option<&Helper> {
        let form = form(code, function)?;
        let same = self.helpers.get(&form.text)?;
        if impl_head(code.m, function.at).is_some() {
            return None;
        }
        let meaning = meaning(code, function, &form);
        let is_built = |helper: &Helper| {
            helper.gates.is_empty() || {
                let own = gates(&cfg_spans(code.m, code.src), function.at);
                helper.gates.iter().all(|gate| own.contains(gate))
            }
        };
        same.iter().find(|helper| helper.meaning.is_same(&meaning) && can_call(path, helper, manifests) && is_built(helper))
    }
}

/// The copies in the test code of `file`. `module_cfgs` are the predicates that its module inherits.
pub(super) fn hits(file: &File, module_cfgs: &[String], shared: &Shared, manifests: &Manifests) -> Vec<Hit> {
    let only_tests = module_cfgs.iter().any(|pred| test_only(pred));
    if !only_tests && file.regions.is_empty() {
        return vec![];
    }
    let mut hits = vec![];
    for (function, helper) in shared.copies(file.path, Code { src: file.src, m: &file.m }, manifests) {
        let counts = (only_tests || in_regions(&file.regions, function.at)) && file.tests.iter().all(|test| test.fn_at != function.at);
        if !counts || shared.listed.contains(&(file.path.to_owned(), full_name(&file.m, &function))) {
            continue;
        }
        let note = format!("`{}` does the same as `{}` in {}", function.name, helper.name, helper.path);
        let mut hit = file.hit(function.at, Rule::CopiedHelper, "", note);
        hit.last = file.lines.of(function.body.1);
        hits.push(hit);
    }
    hits
}

/// Fails for the lines of [`LIST`] that name no copy. With a `base`, only for those whose copy the base still
/// has and for those that the list of the base does not have, so that a change answers for the copies that it
/// removes and the lines that it adds, and not for another change. It also fails for the lines that the change
/// adds without a copy that moved ([`added`]). A base without a list has no lines to compare.
pub(super) fn gone(root: &Path, base: Option<&str>, files: &[String], manifests: &Manifests) -> Result<(), String> {
    let listed = list(&read_small(root, LIST).unwrap_or_default())?;
    let known = base.and_then(|base| read_git_blob_verbatim(root, base, LIST, MAX_FILE)).map(|text| list(&text)).transpose()?;
    let added = known.as_ref().map_or(vec![], |known| added(&listed, known));
    if !added.is_empty() {
        return Err(format!(
            "test-lint: lines can only be taken away from {LIST}. Call the shared functions and remove these lines:\n  {}",
            joined(added)
        ));
    }
    let homes: Vec<String> = files.iter().filter(|path| is_shared(path)).cloned().collect();
    let mut gone = missing(listed, &Shared::of(&read_all(root, &homes)?), manifests, &|path| read_small(root, path));
    if let Some(base) = base.filter(|_| !gone.is_empty()) {
        let sizes = base_blob_sizes(root, base).ok_or_else(|| format!("test-lint: cannot list the files of {base}"))?;
        let paths: BTreeSet<&str> =
            sizes.keys().map(String::as_str).filter(|path| is_shared(path)).chain(gone.iter().map(|(path, _)| path.as_str())).collect();
        let paths: Vec<&str> = paths.into_iter().collect();
        let texts = base_texts(root, base, &paths, &sizes, MAX_FILE).ok_or_else(|| format!("test-lint: cannot read the files of {base}"))?;
        let before: Vec<(String, String)> = texts.iter().map(|(path, src)| (path.clone(), src.clone())).collect();
        let members: Vec<String> = sizes.keys().cloned().collect();
        let manifests = Manifests::of(&members, &|path| read_git_blob_verbatim(root, base, path, MAX_FILE));
        let older: HashSet<Listed> = missing(gone.clone(), &Shared::of(&before), &manifests, &|path| texts.get(path).cloned()).into_iter().collect();
        gone.retain(|line| !older.contains(line) || known.as_ref().is_some_and(|known| !known.contains(line)));
    }
    if gone.is_empty() {
        return Ok(());
    }
    Err(format!("test-lint: {LIST} lists helpers that are no copies. Remove these lines:\n  {}", joined(gone)))
}

/// The lines as [`LIST`] has them, for a message.
fn joined(lines: Vec<Listed>) -> String {
    lines.into_iter().map(|(path, function)| format!("{path} {function}")).collect::<Vec<_>>().join("\n  ")
}

/// The lines of `listed` that are not in `known` and do not stand for a line of the same function that is gone
/// from it, which a copy that moves leaves.
fn added(listed: &[Listed], known: &[Listed]) -> Vec<Listed> {
    let name = |line: &Listed| line.1.rsplit("::").next().map(str::to_owned);
    let mut left: Vec<&Listed> = known.iter().filter(|line| !listed.contains(line)).collect();
    let mut is_added = |line: &Listed| {
        let moved = left.iter().position(|old| name(old) == name(line));
        moved.map(|at| left.swap_remove(at)).is_none()
    };
    listed.iter().filter(|line| !known.contains(line) && is_added(line)).cloned().collect()
}

/// The lines among `listed` that name no copy in the files that `read` gives.
fn missing(listed: Vec<Listed>, shared: &Shared, manifests: &Manifests, read: &(dyn Fn(&str) -> Option<String> + Sync)) -> Vec<Listed> {
    let paths: BTreeSet<String> = listed.iter().map(|(path, _)| path.clone()).collect();
    let paths: Vec<String> = paths.into_iter().collect();
    let found = parallel::map(&paths, |path| {
        let src = read(path).unwrap_or_default();
        let m = mask(&src);
        let code = Code { src: src.as_bytes(), m: &m };
        shared.copies(path, code, manifests).into_iter().map(|(function, _)| (path.clone(), full_name(&m, &function))).collect::<Vec<Listed>>()
    });
    let found: HashSet<Listed> = found.into_iter().flatten().collect();
    listed.into_iter().filter(|line| !found.contains(line)).collect()
}

/// The lines of the text of [`LIST`], without the ones that start with `#`.
fn list(text: &str) -> Result<Vec<Listed>, String> {
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'));
    lines
        .map(|line| match line.split_once(' ') {
            Some((path, function)) if !function.contains(' ') => Ok((path.to_owned(), function.to_owned())),
            _ => Err(format!("test-lint: a line of {LIST} is a file and a function with one space between them, not `{line}`")),
        })
        .collect()
}

/// Whether the file is a shared test module.
fn is_shared(path: &str) -> bool {
    path.starts_with(INCLUDED) || KITS.iter().any(|(kit, _)| *kit == crate_of(path)) || testing_parent(path).is_some()
}

/// For `<folder>/testing.rs` and the files in `<folder>/testing/`, in the sources of a crate: `<folder>/`.
fn testing_parent(path: &str) -> Option<&str> {
    let at = path.find("/testing.rs").or_else(|| path.find("/testing/"))?;
    let parent = &path[..=at];
    parent.contains("/src/").then_some(parent)
}

/// Whether the code in the file `from` can call `helper`.
fn can_call(from: &str, helper: &Helper, manifests: &Manifests) -> bool {
    let (own, home) = (crate_of(from), crate_of(&helper.path));
    if helper.path.starts_with(INCLUDED) {
        return from.starts_with("crates/engine/src/") || manifests.names(&own, ENGINE_TEST_SUPPORT);
    }
    if let Some((kit, givers)) = KITS.iter().find(|(kit, _)| *kit == home) {
        // A file in `tests/` is a crate of its own, which has the types of the kit.
        let has_other_types = || from.starts_with(&format!("{own}/src/")) && manifests.is_built_with(kit, &own);
        return helper.open && givers.iter().any(|giver| manifests.names(&own, giver)) && !has_other_types();
    }
    let Some(parent) = testing_parent(&helper.path) else { return false };
    // A test crate that was split off, such as `crates/ui-egui-tests-panels`.
    let split = || own.strip_prefix(&home).is_some_and(|rest| rest.starts_with("-tests-"));
    from.starts_with(parent) || (helper.open && parent == format!("{home}/src/") && split())
}

/// A function: its name, its `fn`, its signature after the name, and its body with the braces.
struct Function {
    name: String,
    at: usize,
    signature: Span,
    body: Span,
}

/// The functions of a file whose bodies can be compared.
fn functions(code: Code) -> Vec<Function> {
    let function = |at: usize| {
        let (name, _, open, close) = item_at(code.m, at)?;
        let after = skip_ws(code.m, at + "fn".len()) + name.len();
        let name = String::from_utf8_lossy(name).into_owned();
        (close - open <= MAX_BODY).then_some(Function { name, at, signature: (after, open), body: (open, close) })
    };
    words(code.m, b"fn", 0, code.m.len()).into_iter().filter_map(function).collect()
}

/// Whether the function at `at` is `pub`, or `Some(false)` for `pub(crate)` and the like. `None` for a private one.
fn visibility(m: &[u8], at: usize) -> Option<bool> {
    let mut before = m[..at].trim_ascii_end();
    for word in [b"unsafe".as_slice(), b"async", b"const"] {
        before = before.strip_suffix(word).unwrap_or(before).trim_ascii_end();
    }
    if before.ends_with(b"pub") {
        return Some(true);
    }
    let open = before.strip_suffix(b")")?.iter().rposition(|&c| c == b'(')?;
    before[..open].trim_ascii_end().ends_with(b"pub").then_some(false)
}

/// The predicates of the `cfg` attributes of a file whose item holds `at`, without the ones that every test
/// build fulfills.
fn gates(spans: &[CfgSpan], at: usize) -> Vec<String> {
    cfgs_at(spans, at).into_iter().map(|(pred, ..)| pred).filter(|pred| pred != "test").collect()
}

/// The function with the inline modules that it is in, as [`LIST`] names it.
fn full_name(m: &[u8], function: &Function) -> String {
    let mut names = inline_modules(m, function.at);
    names.push(function.name.clone());
    names.join("::")
}

/// The function as a caller writes it, with the module of its file.
fn call_name(path: &str, m: &[u8], function: &Function) -> String {
    let stem = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".rs");
    let name = full_name(m, function);
    if matches!(stem, "lib" | "mod" | "tests") { name } else { format!("{stem}::{name}") }
}

/// What two functions that do the same have in common.
struct Form {
    text: String,
    /// The names in the body that a file can give a meaning, in the order of the body.
    free: Vec<String>,
}

/// The form of a function, or `None` for a method and for a body that is too small.
fn form(code: Code, function: &Function) -> Option<Form> {
    let signature = without_references(code_words(code, function.signature));
    if signature.iter().any(|w| w == "self") {
        return None;
    }
    // Read with its `{`, which tells a tuple at the start from the parameters of a signature.
    let body = code_words(code, function.body).split_off(1);
    if body.len() < MIN_WORDS {
        return None;
    }
    let mut bound = bound_names(&body);
    bound.extend(parameters(&signature));
    let mut names = Names { bound: &bound, given: HashMap::new() };
    let signature = names.renamed(&signature);
    let body_words = names.renamed(&body);
    let own: BTreeSet<&String> = body_words.iter().filter(|w| is_word(w) && !KEYWORDS.contains(&w.as_str())).collect();
    if own.len() < MIN_NAMES {
        return None;
    }
    Some(Form { text: format!("{} {{ {} }}", signature.join(" "), body_words.join(" ")), free: free_names(&body, &bound) })
}

/// The names among `words` that a file can give a meaning, in their order: no member, no label in front of a
/// `:`, and none of `bound`. The key `KEY` of `json!({KEY: 1})` is an expression and no label.
fn free_names(words: &[String], bound: &HashSet<String>) -> Vec<String> {
    let mut free: Vec<String> = vec![];
    // For each open bracket, whether it is the `{` of an object in a macro, which has no type in front of it.
    let mut objects: Vec<bool> = vec![];
    for (i, word) in words.iter().enumerate() {
        let before = i.checked_sub(1).map_or("", |i| words[i].as_str());
        match word.as_str() {
            "(" | "[" | "{" => objects.push(word == "{" && matches!(before, "(" | "[" | "{" | "," | ":" | "!")),
            ")" | "]" | "}" => {
                objects.pop();
            }
            _ => {}
        }
        let member = matches!(before, "." | "::");
        let is_key = objects.last() == Some(&true) && matches!(before, "{" | ",");
        let label = !is_key && words.get(i + 1).is_some_and(|after| after == ":");
        if is_name(word) && !member && !label && !bound.contains(word) && !PRIMITIVES.contains(&word.as_str()) && !free.contains(word) {
            free.push(word.clone());
        }
    }
    free
}

/// The words of a signature without its lifetimes, the `mut` in front of a parameter, and the `&` and `mut` in
/// front of the type of a parameter. The references inside a type stay, and so does the second `&` of `&&T`.
fn without_references(words: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::with_capacity(words.len());
    // Whether the `&` in front of this type is left out already.
    let mut is_outer = false;
    for word in words {
        let before = kept.last().map_or("", String::as_str);
        let left_out = match word.as_str() {
            "&" if before == ":" => !std::mem::replace(&mut is_outer, true),
            "mut" => matches!(before, "(" | "," | ":"),
            word => word.starts_with('\''),
        };
        if !left_out {
            is_outer = false;
            kept.push(word);
        }
    }
    kept
}

/// What the free names of a function stand for in its file.
#[derive(Clone)]
struct Meaning {
    /// The items that the file declares, and what the names in those stand for.
    items: String,
    /// The paths of the constants and functions that the file imports by name.
    imports: BTreeMap<String, String>,
}

impl Meaning {
    /// Whether the names stand for the same items in both files. A name that only one of them imports by name
    /// does not count.
    fn is_same(&self, other: &Meaning) -> bool {
        let is_one = |(name, path): (&String, &String)| other.imports.get(name).is_none_or(|import| is_one_item(path, import));
        self.items == other.items && self.imports.iter().all(is_one)
    }
}

/// Whether the imports `a` and `b` of one name in two files lead to one item: the same path in the same crate,
/// where `crate` can be the crate that the other file names. A path from `super` or `self` leads to another
/// module in each file.
fn is_one_item(a: &str, b: &str) -> bool {
    let (Some((a_root, a_rest)), Some((b_root, b_rest))) = (a.split_once("::"), b.split_once("::")) else { return false };
    let is_relative = |root: &str| matches!(root, "super" | "self");
    a_rest == b_rest && !is_relative(a_root) && !is_relative(b_root) && (a_root == b_root || a_root == "crate" || b_root == "crate")
}

/// The path of `imports` that brings in `name`, also as the other name of a constant. The paths have no spaces,
/// so `WIDTH as SIZE` is `WIDTHasSIZE`, and a constant has no small letters of its own.
fn import_path<'i>(imports: &'i [(usize, String)], name: &str) -> Option<&'i str> {
    let is_constant = !name.contains(|c: char| c.is_lowercase());
    let renames = |path: &&str| path.strip_suffix(name).is_some_and(|path| path.ends_with("as"));
    import_of(imports, name).or_else(|| imports.iter().map(|(_, path)| path.as_str()).filter(|_| is_constant).find(renames))
}

/// What the free names of a function stand for where its file declares or imports them.
fn meaning(code: Code, function: &Function, own: &Form) -> Meaning {
    let mut seen = vec![function.name.clone()];
    let mut next: Vec<String> = own.free.iter().rev().cloned().collect();
    let paths: Vec<(usize, String)> = imports_at(code.m).collect();
    let (mut items, mut imports) = (String::new(), BTreeMap::new());
    while let Some(name) = next.pop() {
        if seen.contains(&name) {
            continue;
        }
        if let Some((item, free)) = declared(code, &name) {
            items += &format!("{name} = {item}\n");
            next.extend(free.into_iter().rev());
        } else if let Some(path) = import_path(&paths, &name).filter(|_| !is_type(&name)) {
            imports.insert(name.clone(), path.to_owned());
        }
        seen.push(name);
    }
    Meaning { items, imports }
}

/// Whether the name is written as the name of a type, which several crates can hand on.
fn is_type(name: &str) -> bool {
    name.starts_with(|c: char| c.is_uppercase()) && name.contains(|c: char| c.is_lowercase())
}

/// The item that a file declares under `name`, and the free names in it.
fn declared(code: Code, name: &str) -> Option<(String, Vec<String>)> {
    let m = code.m;
    let whole = |span: Span| {
        let words = code_words(code, span);
        let mut bound = bound_names(&words);
        bound.extend(parameters(&words));
        (words.join(" "), free_names(&words, &bound))
    };
    for at in words(m, name.as_bytes(), 0, m.len()) {
        let before = m[..at].trim_ascii_end();
        let keyword = ["fn", "const", "static", "struct", "enum", "union", "type", "trait"].into_iter().find(|word| {
            before.strip_suffix(word.as_bytes()).is_some_and(|rest| rest.last().is_none_or(|c| !c.is_ascii_alphanumeric() && *c != b'_'))
        });
        let Some(keyword) = keyword else { continue };
        if keyword == "fn" {
            // One without a body, or too long to compare, is known by its place.
            let Some(function) = functions(code).into_iter().find(|f| f.signature.0 == at + name.len()) else {
                return Some((at.to_string(), vec![]));
            };
            return Some(match form(code, &function) {
                Some(form) => (form.text, form.free),
                None => whole((function.signature.0, function.body.1)),
            });
        }
        let ends_in_block = matches!(keyword, "struct" | "enum" | "union" | "trait");
        return Some(whole((at, item_end(m, at, ends_in_block))));
    }
    None
}

/// Where the item whose name is at `at` ends: after its `;`, or after its first block when it `ends_in_block`.
fn item_end(m: &[u8], at: usize, ends_in_block: bool) -> usize {
    let mut i = at;
    while let Some(&c) = m.get(i) {
        match c {
            b';' => return i,
            b'(' | b'[' | b'{' => {
                let Some(close) = matching(m, i) else { break };
                if c == b'{' && ends_in_block {
                    return close + 1;
                }
                i = close;
            }
            _ => {}
        }
        i += 1;
    }
    m.len()
}

/// The words of a piece of code without its comments and the paths in front of its names. A string is one word.
fn code_words(code: Code, (from, to): Span) -> Vec<String> {
    let m = &code.m[..to];
    let mut found = vec![];
    let mut at = skip_ws(m, from);
    while at < to {
        let end = word_end(m, at).min(to);
        let word = String::from_utf8_lossy(&code.src[at..end]);
        found.push(if word.starts_with(|c: char| c.is_ascii_digit()) { word.replace('_', "") } else { word.into_owned() });
        at = skip_ws(m, end);
    }
    without_paths(&found)
}

/// Where the word that starts at `at` in the masked text ends.
fn word_end(m: &[u8], at: usize) -> usize {
    let name = name_at(m, at).1;
    if name > at {
        return name;
    }
    let closing = |quote: u8| m[at + 1..].iter().position(|&c| c == quote).map_or(m.len(), |n| at + n + 2);
    match (m[at], m.get(at + 1)) {
        (b'"', _) => closing(b'"'),
        (b'\'', Some(b' ')) => closing(b'\''),
        // A lifetime.
        (b'\'', Some(_)) => name_at(m, at + 1).1,
        (b':', Some(b':')) | (b'|', Some(b'|')) => at + 2,
        _ => at + 1,
    }
}

/// The words with the last part of each path: a macro alone, a type with what follows it, and otherwise the last
/// two names, without `crate`, `self` and `super`. A comma before a closing bracket is left out when it does not
/// make a tuple.
fn without_paths(words: &[String]) -> Vec<String> {
    let mut found = Vec::with_capacity(words.len());
    let mut at = 0;
    while at < words.len() {
        let mut end = at + 1;
        if is_name(&words[at]) || matches!(words[at].as_str(), "crate" | "self" | "super") {
            while words.get(end).is_some_and(|w| w == "::") && words.get(end + 1).is_some_and(|w| is_name(w) || w == "super") {
                end += 2;
            }
        }
        let closes = |i: usize| words.get(i).is_some_and(|w| matches!(w.as_str(), ")" | "]" | "}"));
        if words[at] != "," || !closes(end) || makes_tuple(words, at) {
            let path = &words[at..end];
            let is_macro = words.get(end).is_some_and(|w| w == "!") && words.get(end + 1).is_some_and(|w| w != "=");
            found.extend_from_slice(&path[kept_part(path, is_macro)..]);
        }
        at = end;
    }
    found
}

/// Whether the comma at `comma`, which stands before a closing bracket, makes a tuple with one member, as in
/// `(size,)`. The parentheses of a call, a macro or a signature make none.
fn makes_tuple(words: &[String], comma: usize) -> bool {
    let mut depth = 0usize;
    for i in (0..comma).rev() {
        match words[i].as_str() {
            ")" | "]" | "}" => depth += 1,
            "(" if depth == 0 => {
                let before = |n: usize| i.checked_sub(n).map_or("", |at| words[at].as_str());
                return match before(1) {
                    // The arrow of a result or of a `match` arm, and not the end of `::<T>`.
                    ">" => matches!(before(2), "-" | "="),
                    word => !matches!(word, "" | "!" | ")" | "]" | "?") && !is_name(word),
                };
            }
            "(" | "[" | "{" if depth > 0 => depth -= 1,
            "[" | "{" => return false,
            "," if depth == 0 => return false,
            _ => {}
        }
    }
    false
}

/// Where the part of a path starts that [`without_paths`] keeps.
fn kept_part(path: &[String], is_macro: bool) -> usize {
    let last = path.len() - 1;
    if last == 0 || is_macro {
        return last;
    }
    let kind = path.iter().position(|w| w.starts_with(|c: char| c.is_ascii_uppercase()));
    kind.unwrap_or(if matches!(path[last - 2].as_str(), "crate" | "self" | "super") { last } else { last - 2 })
}

/// Whether the word is a name, a number or a text.
fn is_word(word: &str) -> bool {
    word.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '"' | '\''))
}

/// Whether the word is a name that is no keyword.
fn is_name(word: &str) -> bool {
    word.starts_with(|c: char| c.is_alphabetic() || c == '_') && !KEYWORDS.contains(&word)
}

/// Whether the word can be the name of a local.
fn is_local(word: &str) -> bool {
    is_name(word) && !word.starts_with(|c: char| c.is_ascii_uppercase()) && !PRIMITIVES.contains(&word)
}

/// The names of the parameters in the words of a signature, without the patterns that take a value apart.
fn parameters(signature: &[String]) -> Vec<String> {
    let named = |w: &[String]| matches!(w[0].as_str(), "(" | ",") && is_local(&w[1]) && w[2] == ":";
    signature.windows(3).filter(|w| named(w)).map(|w| w[1].clone()).collect()
}

/// The names that `let`, `for`, closures and the arms of a `match` give in a body.
fn bound_names(body: &[String]) -> HashSet<String> {
    let mut bound = HashSet::new();
    let mut closure_ends = 0;
    for (i, word) in body.iter().enumerate() {
        let (from, to) = match word.as_str() {
            "let" => (i + 1, until(body, i + 1, &["=", ";", "else"])),
            // The `for` of an `impl` has no `in`.
            "for" if body.get(until(body, i + 1, &["in"])).is_some_and(|w| w == "in") => (i + 1, until(body, i + 1, &["in"])),
            "|" if i >= closure_ends && starts_closure(body, i) => {
                closure_ends = until(body, i + 1, &["|"]) + 1;
                (i + 1, closure_ends - 1)
            }
            "=" if body.get(i + 1).is_some_and(|w| w == ">") => (arm_start(body, i), i),
            _ => continue,
        };
        for at in from..to.min(body.len()) {
            let called = body.get(at + 1).is_some_and(|w| matches!(w.as_str(), "(" | "{" | "::" | "!"));
            let member = at > 0 && matches!(body[at - 1].as_str(), "." | "::");
            if is_local(&body[at]) && !called && !member {
                bound.insert(body[at].clone());
            }
        }
    }
    bound
}

/// Whether the `|` at `i` starts the parameters of a closure, and is no operator.
fn starts_closure(body: &[String], i: usize) -> bool {
    i == 0 || matches!(body[i - 1].as_str(), "(" | "," | "=" | "{" | ";" | "[" | "&" | ">" | "|" | "move" | "return" | "else")
}

/// The first of the words `ends` at or after `from` that is outside brackets, or the end of what holds `from`.
fn until(body: &[String], from: usize, ends: &[&str]) -> usize {
    let mut depth = 0usize;
    for (i, word) in body.iter().enumerate().skip(from) {
        match word.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" if depth == 0 => return i,
            ")" | "]" | "}" => depth -= 1,
            word if depth == 0 && ends.contains(&word) => return i,
            _ => {}
        }
    }
    body.len()
}

/// The start of the pattern of a `match` arm whose `=>` is at `arrow`.
fn arm_start(body: &[String], arrow: usize) -> usize {
    let mut depth = 0usize;
    for i in (0..arrow).rev() {
        match body[i].as_str() {
            // The block of the arm before this one.
            "}" if depth == 0 && i + 1 < arrow && !matches!(body[i + 1].as_str(), "|" | "if") => return i + 1,
            ")" | "]" | "}" => depth += 1,
            "(" | "[" | "{" if depth == 0 => return i + 1,
            "(" | "[" | "{" => depth -= 1,
            "," if depth == 0 => return i + 1,
            _ => {}
        }
    }
    0
}

/// An open bracket.
struct Bracket {
    /// Whether it holds the fields of a type.
    fields: bool,
    /// For a macro that takes a format string, which of its arguments that is.
    format: Option<usize>,
    /// The number of the argument that is read.
    argument: usize,
    /// Whether it is the `<` of generic arguments or a qualified path.
    generic: bool,
}

/// Which argument of the macro `name` is its format string.
fn format_argument(name: &str) -> Option<usize> {
    match name {
        "format" | "format_args" | "print" | "println" | "eprint" | "eprintln" | "panic" | "unreachable" | "todo" | "unimplemented" => Some(0),
        "write" | "writeln" => Some(1),
        _ => Some(guard_arg_count(name)).filter(|&n| n > 0),
    }
}

/// The numbers of the parameters and locals of a function.
struct Names<'a> {
    bound: &'a HashSet<String>,
    given: HashMap<String, usize>,
}

impl Names<'_> {
    /// The name that stands for `name`, numbered in the order in which the names appear.
    fn give(&mut self, name: &str) -> String {
        let next = self.given.len();
        format!("%{}", self.given.entry(name.to_owned()).or_insert(next))
    }

    /// The words with a number for each parameter and local.
    fn renamed(&mut self, words: &[String]) -> Vec<String> {
        let mut found = Vec::with_capacity(words.len());
        let mut open: Vec<Bracket> = vec![];
        for (i, word) in words.iter().enumerate() {
            let before = i.checked_sub(1).map_or("", |i| words[i].as_str());
            let after = words.get(i + 1).map_or("", String::as_str);
            match word.as_str() {
                "(" | "[" | "{" => {
                    let fields = word == "{" && before.starts_with(|c: char| c.is_ascii_uppercase());
                    let format = i.checked_sub(2).filter(|_| before == "!").and_then(|name| format_argument(&words[name]));
                    open.push(Bracket { fields, format, argument: 0, generic: false });
                }
                ")" | "]" | "}" => {
                    open.pop();
                }
                // The commas in `read::<A, B>(name)` and `<Pair<A, B> as Lookup>::get(name)` stay inside the type.
                "<" if opens_angle(before.as_bytes()) || open.last().is_some_and(|bracket| bracket.generic) => {
                    open.push(Bracket { fields: false, format: None, argument: 0, generic: true });
                }
                ">" if before != "-" && open.last().is_some_and(|bracket| bracket.generic) => {
                    open.pop();
                }
                "," => {
                    if let Some(bracket) = open.last_mut() {
                        bracket.argument += 1;
                    }
                }
                _ => {}
            }
            if word.starts_with('"') {
                let is_format = open.last().is_some_and(|bracket| bracket.format == Some(bracket.argument));
                found.push(if is_format { self.captures(word) } else { word.clone() });
                continue;
            }
            let in_fields = open.last().is_some_and(|bracket| bracket.fields) && matches!(before, "{" | ",");
            let is_field = in_fields && after == ":";
            if !self.bound.contains(word) || matches!(before, "." | "::") || matches!(after, "::" | "!") || is_field {
                found.push(word.clone());
                continue;
            }
            // `Effect { params }` is `Effect { params: params }`.
            if in_fields && matches!(after, "," | "}") {
                found.extend([word.clone(), ":".to_owned()]);
            }
            let name = self.give(word);
            found.push(name);
        }
        found
    }

    /// A format string with the parameters and locals that it shows, as in `"{id}: {e:?}"`, renamed.
    fn captures(&mut self, text: &str) -> String {
        let mut found = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let (before, inside) = rest.split_at(open + 1);
            found += before;
            rest = inside;
            if let Some(escaped) = rest.strip_prefix('{') {
                found.push('{');
                rest = escaped;
                continue;
            }
            let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
            if self.bound.contains(&rest[..end]) && rest[end..].starts_with(['}', ':']) {
                found += &self.give(&rest[..end]);
                rest = &rest[end..];
            }
        }
        found + rest
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::testing::changed_repo;
    use super::super::undeclared_read::Manifests;
    use super::super::{Ctx, File, finish, git, hits_since, is_scanned, lint_file, read_small};
    use super::{LIST, Shared, can_call, gone};

    const CALLS: &str = "crates/engine/src/tests/support/shared/calls.rs";
    const UNIT: &str = "crates/engine/src/cmd/wand/tests.rs";
    const UNDO_LEN: &str = "pub fn undo_len(s: &Session) -> usize {\n    s.doc().unwrap().history.undo.len()\n}\n";
    const COPY: &str = "fn steps(session: &Session) -> usize {\n    session.doc().unwrap().history.undo.len()\n}\n";

    /// The manifests of a tree with the crates of this repository that matter to the rule.
    const MANIFESTS: &[(&str, &str)] = &[
        ("crates/engine", "[package]\nname = \"engine\"\n[dev-dependencies]\ntestkit = { workspace = true }\n"),
        ("crates/engine-test-support", "[package]\nname = \"support\"\n[dependencies]\nengine = { workspace = true }\n"),
        ("crates/engine-tests-draw", "[package]\nname = \"draw\"\n[dev-dependencies]\nsupport = { workspace = true }\n"),
        ("crates/testkit", "[package]\nname = \"testkit\"\n[dependencies]\nengine = { workspace = true }\ncore = { workspace = true }\n"),
        ("crates/testkit-core", "[package]\nname = \"core\"\n"),
        ("crates/mcp", "[package]\nname = \"mcp\"\n[dev-dependencies]\ntestkit = { workspace = true }\n"),
        ("crates/svg", "[package]\nname = \"svg\"\n[dev-dependencies]\ntestkit = { package = \"core\", path = \"../testkit-core\" }\n"),
    ];

    fn manifests() -> Manifests {
        let files: Vec<String> = MANIFESTS.iter().map(|(folder, _)| format!("{folder}/src/lib.rs")).collect();
        let read = |path: &str| MANIFESTS.iter().find(|(folder, _)| path == format!("{folder}/Cargo.toml")).map(|(_, text)| (*text).to_owned());
        Manifests::of(&files, &read)
    }

    fn ctx(home: &str, helpers: &str) -> Ctx {
        Ctx { shared: Shared::of(&[(home.to_owned(), helpers.to_owned())]), manifests: manifests(), ..Ctx::default() }
    }

    /// The notes about `src` at `path` beside a shared module with `helpers` at `home`.
    fn notes(home: &str, helpers: &str, path: &str, src: &str) -> Vec<String> {
        lint_file(path, src, &ctx(home, helpers)).into_iter().filter(|h| h.rule.id() == "copied-helper").map(|h| h.note).collect()
    }

    #[test]
    fn a_helper_that_does_the_same_under_other_names_is_reported() {
        let run =
            "pub fn run(s: &mut Session, id: &str, p: Value) -> Value {\n    s.execute(id, &p).unwrap_or_else(|e| panic!(\"{id} {p}: {e}\"))\n}\n";
        let effect = "pub fn effect(id: &str, params: Value) -> Effect {\n    Effect { id: id.into(), params, visible: true }\n}\n";
        let ids = "pub fn ids(v: &Value) -> Vec<u64> {\n    let mut all = vec![];\n    for id in v[\"ids\"].as_array().unwrap() {\n        match id.as_u64() {\n            Some(n) if n > 0 => all.push(n),\n            _ => panic!(\"no id\"),\n        }\n    }\n    all\n}\n";
        for (shared, copy) in [
            (UNDO_LEN, COPY),
            (
                UNDO_LEN,
                "fn undo_len(s: &vectorcraft_engine::Session) -> usize {\n    // The steps.\n    s.doc()\n        .unwrap()\n        .history\n        .undo\n        .len()\n}\n",
            ),
            (
                run,
                "fn go(s: &mut Session, cmd: &str, params: Value) -> Value {\n    s.execute(cmd, &params).unwrap_or_else(|err| panic!(\"{cmd} {params}: {err}\",))\n}\n",
            ),
            (
                effect,
                "fn fx(name: &str, p: serde_json::Value) -> Effect {\n    vectorcraft_doc::Effect { id: name.into(), params: p, visible: true }\n}\n",
            ),
            (
                "pub(in crate::tests) fn told(s: &Session, n: usize) -> String {\n    format!(\"é{n} {{n}} \\\"{n:?}\\\"\") + s.name().trim_end_matches('\"')\n}\n",
                "fn said(doc: &Session, count: usize) -> String {\n    format!(\"é{count} {{n}} \\\"{count:?}\\\"\") + doc.name().trim_end_matches('\"')\n}\n",
            ),
            (
                ids,
                &ids.replace("pub fn ids", "fn made")
                    .replace("(n)", "(x)")
                    .replace("if n", "if x")
                    .replace("all", "found")
                    .replace("for id", "for one")
                    .replace("match id", "match one"),
            ),
            (
                "pub fn one(name: &str, n: usize) {\n    assert_eq!(n.count_ones(), 1, \"{name}: {n}\");\n    assert!(name.len() < 9, \"{name}\");\n}\n",
                "fn single(what: &str, mut bits: usize) {\n    assert_eq!(bits.count_ones(), 1, \"{what}: {bits}\",);\n    assert!(what.len() < 9, \"{what}\");\n}\n",
            ),
        ] {
            let found = notes(CALLS, shared, UNIT, copy);
            assert_eq!(found.len(), 1, "{copy}");
            assert!(found[0].contains("`calls::") && found[0].ends_with(CALLS), "{}", found[0]);
        }
    }

    #[test]
    fn a_helper_that_does_something_else_is_not_reported() {
        let near = "pub fn all_near(a: &[f64], b: &[f64]) -> bool {\n    a.iter().zip(b).map(near).all(|d| d < 1e-6)\n}\n";
        let made = "pub fn made(name: String, label: String) -> Made {\n    Made { name, label, size: 4, shown: true, locked: false }\n}\n";
        let plain = "pub fn plain(name: &str) -> String {\n    name.trim().replace(\"{name}\", \"\").trim_end().to_owned()\n}\n";
        let labeled = "pub fn labeled(left: u32) -> Value {\n    json!({\"label\": \"{left}\", \"value\": left, \"shown\": true})\n}\n";
        let total = "pub fn total(values: &[String]) -> usize {\n    values.iter().map(|v| v.trim().len()).sum()\n}\n";
        let sized = "pub fn sized(size: f64) -> Value {\n    serde_json::to_value((size,)).unwrap().as_array().cloned().into()\n}\n";
        let first = "pub fn first(size: f64) -> Value {\n    (size,).serialize(Json).unwrap().as_array().cloned().into()\n}\n";
        let found = "pub fn found(name: &str) {\n    assert_eq!(lookup::<A, Vec<B>>(name), \"{name}\", \"label\");\n}\n";
        let qualified = "pub fn found(name: &str) {\n    assert_eq!(<Pair<A, B> as Lookup>::get(name), \"{name}\", \"label\");\n}\n";
        for (shared, other) in [
            (first, first.replace("(size,)", "(size)")),
            (found, found.replace("name", "input")),
            (qualified, qualified.replace("name", "input")),
            (total, total.replace("&[String]", "&&[String]")),
            (plain, plain.replace("name", "input")),
            (labeled, labeled.replace("left", "right")),
            (total, total.replace("&[String]", "&[&String]")),
            (sized, sized.replace("(size,)", "(size)")),
            (UNDO_LEN, COPY.replace("undo.len", "redo.len")),
            (UNDO_LEN, COPY.replace("&Session", "&App")),
            (UNDO_LEN, COPY.replace("usize", "u64")),
            (near, near.replace("pub fn", "fn").replace("map(near)", "map(far)")),
            (near, near.replace("pub fn", "fn").replace("1e-6", "1e-9")),
            (
                made,
                "fn made(name: String, label: String) -> Made {\n    Made { name: label, label: name, size: 4, shown: true, locked: false }\n}\n"
                    .to_owned(),
            ),
            ("pub fn sum(a: f64, b: f64) -> f64 {\n    a + b\n}\n", "fn sum(a: f64, b: f64) -> f64 {\n    a + b\n}\n".to_owned()),
            (
                UNDO_LEN,
                "impl Steps for Session {\n    fn steps(s: &Session) -> usize {\n        s.doc().unwrap().history.undo.len()\n    }\n}\n".to_owned(),
            ),
        ] {
            assert_eq!(notes(CALLS, shared, UNIT, &other), [""; 0], "{other}");
        }
        // A private function of a shared module is nothing that a test can call.
        assert_eq!(notes(CALLS, &UNDO_LEN.replace("pub fn", "fn"), UNIT, COPY), [""; 0]);
    }

    #[test]
    fn a_name_that_a_file_declares_has_to_mean_the_same() {
        let shared = "const SIZE: u32 = 100;\n\npub fn page() -> Session {\n    let mut s = Session::new();\n    s.execute(\"file.new\", &json!({\"width\": SIZE})).unwrap();\n    s\n}\n";
        let copy = shared.replace("pub fn page", "fn blank");
        assert_eq!(notes(CALLS, shared, UNIT, &copy).len(), 1);
        assert_eq!(notes(CALLS, shared, UNIT, &copy.replace("100", "200")), [""; 0], "another size");
        for size in ["const SIZE: u32 = BASE;", "const SIZE: u32 = base();\n\nconst fn base() -> u32 {\n    BASE\n}"] {
            let based = |src: &str, base: u32| src.replace("const SIZE: u32 = 100;", &format!("const BASE: u32 = {base};\n{size}"));
            assert_eq!(notes(CALLS, &based(shared, 100), UNIT, &based(&copy, 100)).len(), 1, "{size}");
            assert_eq!(notes(CALLS, &based(shared, 100), UNIT, &based(&copy, 200)), [""; 0], "{size}, and another base");
        }
        let local = |src: &str| src.replace("= 100;", "= {\n    let width = 10;\n    width * 2\n};");
        let unrelated = format!("{}\nfn width() {{}}\n", local(&copy));
        assert_eq!(notes(CALLS, &local(shared), UNIT, &unrelated).len(), 1, "a local with the name of a function");
        let field = |src: &str| src.replace("= 100;", "= Page { width: 10 }.width;");
        let unrelated = format!("{}\nfn width() {{}}\n", field(&copy));
        assert_eq!(notes(CALLS, &field(shared), UNIT, &unrelated).len(), 1, "a field with the name of a function");
        for (object, is_key) in [
            ("json!({KEY: 1, \"visible\": true, \"count\": 3})", true),
            ("json!({\"visible\": true, \"all\": [{\"count\": 3}, {KEY: 1}]})", true),
            ("json!({\"visible\": true, \"count\": {\"each\": 3, KEY: 1}})", true),
            ("json!({\"visible\": true, \"page\": Page { KEY: 1, size: 3 }})", false),
        ] {
            let keyed = format!("const KEY: &str = \"left\";\n\npub fn keyed() -> Value {{\n    {object}\n}}\n");
            assert_eq!(notes(CALLS, &keyed, UNIT, &keyed).len(), 1, "{object}");
            assert_eq!(notes(CALLS, &keyed, UNIT, &keyed.replace("left", "right")).len(), usize::from(!is_key), "{object}, and another key");
        }
        assert_eq!(notes(CALLS, shared, UNIT, &copy.replace("const SIZE: u32 = 100;", "use super::SIZE;")), [""; 0], "a size from elsewhere");
        let import = |path: &str| shared.replace("const SIZE: u32 = 100;", &format!("use {path};"));
        for (ours, theirs, same) in [
            ("crate::pages::SIZE", "vectorcraft_engine::pages::{SIZE, WIDE}", true),
            ("crate::pages::SIZE", "crate::cards::SIZE", false),
            ("crate::a::pages::SIZE", "crate::b::pages::SIZE", false),
            ("craft_geom::SIZE", "craft_doc::SIZE", false),
            ("crate::a::WIDTH as SIZE", "crate::b::WIDTH as SIZE", false),
            ("crate::a::WIDTH as SIZE", "crate::a::WIDTH as SIZE", true),
            ("super::SIZE", "super::SIZE", false),
            ("crate::SIZE", "crate::SIZE", true),
            ("crate::pages::SIZE", "super::*", true),
        ] {
            assert_eq!(notes(CALLS, &import(ours), UNIT, &import(theirs)).len(), usize::from(same), "{ours} and {theirs}");
        }
        let calls = |step: &str| {
            format!(
                "fn step(s: &mut Session) -> usize {{\n    s.execute(\"{step}\", &json!({{}})).unwrap().len()\n}}\n\npub fn twice(s: &mut Session) -> usize {{\n    let one = step(s);\n    one.max(step(s)).min(40).pow(2)\n}}\n"
            )
        };
        assert_eq!(notes(CALLS, &calls("edit.undo"), UNIT, &calls("edit.undo")).len(), 1);
        assert_eq!(notes(CALLS, &calls("edit.undo"), UNIT, &calls("edit.redo")), [""; 0], "another step");
    }

    #[test]
    fn only_test_code_that_can_call_the_shared_function_is_reported() {
        let (support, kit, core) = ("crates/engine-test-support/src/lib.rs", "crates/testkit/src/lib.rs", "crates/testkit-core/src/lib.rs");
        let (interface, builder) = ("crates/ui-egui/src/testing/history.rs", "crates/tools/src/builder/testing.rs");
        let closed = UNDO_LEN.replace("pub fn", "pub(crate) fn");
        for (home, helpers, from, reported) in [
            (CALLS, UNDO_LEN, "crates/engine-tests-draw/src/cmd/wand.rs", true),
            (CALLS, UNDO_LEN, "crates/engine/tests/it/wand.rs", false),
            (CALLS, UNDO_LEN, "crates/engine/src/tests/support/build.rs", false),
            (CALLS, UNDO_LEN, "crates/mcp/src/tests.rs", false),
            (support, UNDO_LEN, "crates/engine-tests-draw/src/cmd/wand.rs", true),
            (support, UNDO_LEN, UNIT, false),
            (kit, UNDO_LEN, "crates/mcp/src/tests.rs", true),
            (kit, UNDO_LEN, UNIT, false),
            (kit, UNDO_LEN, "crates/engine/tests/it/wand.rs", true),
            (kit, UNDO_LEN, "crates/svg/src/tests.rs", false),
            (kit, closed.as_str(), "crates/mcp/src/tests.rs", false),
            (core, UNDO_LEN, "crates/mcp/src/tests.rs", true),
            (core, UNDO_LEN, "crates/svg/src/tests.rs", true),
            (interface, UNDO_LEN, "crates/ui-egui/src/panels/tests.rs", true),
            (interface, closed.as_str(), "crates/ui-egui/src/panels/tests.rs", true),
            (interface, UNDO_LEN, "crates/ui-egui-tests-panels/src/layers.rs", true),
            (interface, closed.as_str(), "crates/ui-egui-tests-panels/src/layers.rs", false),
            (interface, UNDO_LEN, "crates/ui-dialogs/src/tests.rs", false),
            (builder, UNDO_LEN, "crates/tools/src/builder/tests.rs", true),
            (builder, UNDO_LEN, "crates/tools/src/pen/tests.rs", false),
        ] {
            assert_eq!(!notes(home, helpers, from, COPY).is_empty(), reported, "{home} from {from}");
        }
        let gated = |cfg: &str, src: &str| format!("#[cfg({cfg})]\n{src}");
        let on_windows = gated("windows", UNDO_LEN);
        assert_eq!(notes(CALLS, &on_windows, UNIT, &gated("unix", COPY)), [""; 0], "another system");
        assert_eq!(notes(CALLS, &on_windows, UNIT, COPY), [""; 0], "every system");
        assert_eq!(notes(CALLS, &on_windows, UNIT, &gated("windows", COPY)).len(), 1, "the same system");
        assert_eq!(notes(CALLS, &gated("test", UNDO_LEN), UNIT, COPY).len(), 1, "a shared function for test builds");
        let code = "crates/engine/src/cmd/wand.rs";
        assert_eq!(notes(CALLS, UNDO_LEN, code, COPY), [""; 0], "code that ships");
        let inline = format!("#[cfg(test)]\nmod tests {{\n{COPY}}}\n");
        assert_eq!(notes(CALLS, UNDO_LEN, code, &inline).len(), 1, "an inline test module");
        let only_tests = Ctx { module_cfgs: [(code.to_owned(), vec!["test".to_owned()])].into(), ..ctx(CALLS, UNDO_LEN) };
        assert_eq!(lint_file(code, COPY, &only_tests).len(), 1, "a module that only tests load");
        let unknown = Shared::of(&[(support.to_owned(), UNDO_LEN.to_owned())]);
        let helper = unknown.helpers.values().next().unwrap().first().unwrap();
        assert!(!can_call("crates/new/src/tests.rs", helper, &manifests()), "a crate without a manifest");
    }

    #[test]
    fn the_hit_names_the_shared_function_and_takes_a_reason() {
        let ctx = ctx(CALLS, UNDO_LEN);
        let src = format!("use super::*;\n\n{COPY}");
        let found = lint_file(UNIT, &src, &ctx);
        assert_eq!(found.iter().map(|h| (h.first, h.last)).collect::<Vec<_>>(), [(3, 5)]);
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains(&format!("`steps` does the same as `calls::undo_len` in {CALLS}")), "{failed}");
        let allowed = src.replace("fn steps", "// test-lint: allow copied-helper the two types only share their names\nfn steps");
        assert_eq!(lint_file(UNIT, &allowed, &ctx), []);
        // A long literal and an unfinished file are read to their ends.
        for broken in ["fn steps(s: &Session) -> usize {\n    s.doc(\"", "fn steps(", "fn steps() { '"] {
            assert_eq!(super::hits(&File::new(UNIT, broken), &[], &ctx.shared, &ctx.manifests).len(), 0, "{broken}");
        }
    }

    /// A repository with the files of `base`, and its tree. The index and the work tree have the files of `work`.
    fn repo(base: &[(&str, &str)], work: &[(&str, &str)]) -> (tempfile::TempDir, String) {
        let (repo, tree) = changed_repo(base, work);
        git(repo.path(), &["add", "-A"]).unwrap();
        (repo, tree)
    }

    fn scanned(root: &Path) -> Vec<String> {
        crate::repo_files(root).unwrap().into_iter().filter(|path| is_scanned(path)).collect()
    }

    #[test]
    fn a_line_of_the_list_covers_a_copy_only_when_the_base_has_the_line() {
        let line = format!("# The copies.\n{UNIT} steps\n");
        let edited = COPY.replace("steps", "steps /* to undo */");
        let moved = "crates/engine/src/cmd/lasso/tests.rs";
        let moved_line = format!("{moved} steps\n");
        let shared = (CALLS, UNDO_LEN);
        let sized = "const SIZE: u32 = 100;\n\npub fn page() -> Session {\n    Session::new().sized(SIZE, \"page\").unwrap().shown(true)\n}\n";
        let same_size = sized.replace("pub fn page", "fn blank");
        let other_size = same_size.replace("100", "200");
        let allowed = COPY.replace("fn steps", "// test-lint: allow copied-helper another type\nfn steps");
        type Files<'a> = &'a [(&'a str, &'a str)];
        let cases: [(&str, Files, Files, usize); _] = [
            ("a constant that gets the shared value", &[(CALLS, sized), (UNIT, &other_size)], &[(CALLS, sized), (UNIT, &same_size)], 1),
            ("a reason that is gone", &[shared, (UNIT, &allowed)], &[shared, (UNIT, COPY)], 1),
            ("a new copy", &[shared], &[shared, (UNIT, COPY)], 1),
            ("a new copy with a new line", &[shared], &[shared, (UNIT, COPY), (LIST, &line)], 1),
            ("an edit of a listed copy", &[shared, (UNIT, COPY), (LIST, &line)], &[shared, (UNIT, &edited), (LIST, &line)], 0),
            ("a copy that is older than the shared function", &[(UNIT, COPY)], &[shared, (UNIT, COPY)], 0),
            ("a listed copy that moves", &[shared, (UNIT, COPY), (LIST, &line)], &[shared, (moved, COPY), (LIST, &moved_line)], 0),
        ];
        for (what, base, work, count) in cases {
            let (repo, tree) = repo(base, work);
            let found = hits_since(repo.path(), &tree, &scanned(repo.path()), Default::default(), &Default::default()).unwrap();
            assert_eq!(found.counted.iter().filter(|h| h.rule.id() == "copied-helper").count(), count, "{what}");
        }
    }

    #[test]
    fn a_line_whose_copy_this_change_removes_has_to_go() {
        let line = format!("{UNIT} steps\n");
        let inline = format!("#[cfg(test)]\nmod tests {{\n{COPY}}}\n");
        let (code, inline_line) = ("crates/engine/src/cmd/wand.rs", "crates/engine/src/cmd/wand.rs tests::steps\n");
        let other = COPY.replace("undo.len", "redo.len");
        let shared = (CALLS, UNDO_LEN);
        let (kit, kit_manifest) = (("crates/testkit/src/lib.rs", UNDO_LEN), ("crates/testkit/Cargo.toml", "[package]\nname = \"testkit\"\n"));
        let (mcp, with_kit) = ("crates/mcp/src/tests.rs", "[package]\nname = \"mcp\"\n[dev-dependencies]\ntestkit = { workspace = true }\n");
        let mcp_line = format!("{mcp} steps\n");
        type Files<'a> = &'a [(&'a str, &'a str)];
        let cases: [(&str, Files, Files, bool, bool); _] = [
            ("the copy is there", &[shared, (UNIT, COPY), (LIST, &line)], &[shared, (UNIT, COPY), (LIST, &line)], true, true),
            ("a copy in an inline module", &[shared], &[shared, (code, &inline), (LIST, inline_line)], true, true),
            ("the copy changed", &[shared, (UNIT, COPY), (LIST, &line)], &[shared, (UNIT, &other), (LIST, &line)], false, false),
            ("the file is gone", &[shared, (UNIT, COPY), (LIST, &line)], &[shared, (LIST, &line)], false, false),
            ("the shared function is gone", &[shared, (UNIT, COPY), (LIST, &line)], &[(UNIT, COPY), (LIST, &line)], false, false),
            ("another change removed the copy", &[shared, (UNIT, &other), (LIST, &line)], &[shared, (UNIT, &other), (LIST, &line)], true, false),
            ("a new line for an old copy", &[shared, (UNIT, COPY), (LIST, "# None.\n")], &[shared, (UNIT, COPY), (LIST, &line)], false, true),
            ("a copy that moves", &[shared, (UNIT, COPY), (LIST, &line)], &[shared, (code, &inline), (LIST, inline_line)], true, true),
            ("a first list", &[shared, (UNIT, &other)], &[shared, (UNIT, &other), (LIST, &line)], true, false),
            ("a new line without a copy", &[shared, (UNIT, &other), (LIST, "# None.\n")], &[shared, (UNIT, &other), (LIST, &line)], false, false),
            (
                "the crate does not name the kit now",
                &[kit, kit_manifest, (mcp, COPY), ("crates/mcp/Cargo.toml", with_kit), (LIST, &mcp_line)],
                &[kit, kit_manifest, (mcp, COPY), ("crates/mcp/Cargo.toml", "[package]\nname = \"mcp\"\n"), (LIST, &mcp_line)],
                false,
                false,
            ),
        ];
        for (what, base, work, since, all) in cases {
            let (repo, tree) = repo(base, work);
            let (root, files) = (repo.path(), scanned(repo.path()));
            let manifests = Manifests::of(&files, &|path| read_small(root, path));
            for (base, passes) in [(Some(tree.as_str()), since), (None, all)] {
                let result = gone(root, base, &files, &manifests);
                assert_eq!(result.is_ok(), passes, "{what}, {base:?}: {result:?}");
                if let Err(message) = result {
                    assert!(message.contains(LIST) && message.ends_with(" steps"), "{message}");
                }
            }
        }
        let (repo, _) = repo(&[], &[(LIST, "crates/engine/src/a.rs\n")]);
        let message = gone(repo.path(), None, &[], &manifests()).unwrap_err();
        assert!(message.contains("`crates/engine/src/a.rs`"), "{message}");
    }
}
