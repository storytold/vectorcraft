//! The `app-table` rule: a table in which more than two rows have room for a whole app.
//!
//! `for (case, app) in [("a line", line()), ("a path", path()), ("a group", group())]` makes every app before the
//! first round of the loop. In a debug build the stack has a place for the app of each row, and the array and its
//! iterator have one more place for each of them. The state of an app takes up to 96 KB and the thread of a test has a
//! stack of 2 MB, so a long table ends the run with a stack overflow.
//!
//! The rule reads the test code in the crates of the interface and of the apps, including modules that only test builds
//! load. A row holds an app when a function or a closure with a name gives it one, also inside a tuple, an array, a
//! struct or a variant, and when it takes one from a local. The declarations of the functions and of the types decide
//! this, in every file of these crates. When several files declare a name, the ones in the nearest folder count, and
//! each of them has to give an app.
//!
//! All rows of a table have one type. When one of them holds an app, every other row has room for one too: a `None`
//! beside a `Some(app())`, and a row that the rule cannot read. An app that a row makes behind a `&`, as in `&app()`,
//! counts for that row alone.
//!
//! These are not reported: a row with a function or a closure that makes the app, an app behind a pointer
//! (`Box::new(app())`, or a struct that keeps it in an `Rc`), a table that takes its apps only from methods, fields, an
//! `if`, a `match` or a pattern, and a table that `map` or `from_fn` makes.
//!
//! A table counts in a change when the base has no such table on that line, or on the line that its code had before it
//! moved. A table that the change does not touch counts too when one of its functions starts to give an app.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use super::flow::{Callable, Source, Span, binding, callables, closure_body, is_method, source, type_name, unborrowed};
use super::moved_code::{Hunks, Moves};
use super::reach::param_spans;
use super::removed_message::kept_to_tests_in;
use super::shared_process::type_head;
use super::thread_spawn::parameter_list;
use super::types::{declared, fields};
use super::{
    File, Hit, Rule, allows, block_tail, changed_files, changed_in, in_regions, is_allowed, is_ident, line_diff, mask, matching, name_at, norm,
    parallel, read_all, read_small, skip_ws, split_args, statement_end, texts_at, untracked, words,
};

/// The crates that make whole apps: the ones of the interface, and the apps.
const CRATES: [&str; 2] = ["crates/ui-", "apps/"];

/// The type of a whole app.
const APP: &str = "VectorcraftApp";

/// Types that have their value in their own memory.
const IN_PLACE: [&str; 6] = ["Cell", "Harness", "Mutex", "Option", "RefCell", "Result"];

/// The most rows with room for an app that a table can have.
const MOST: usize = 2;

/// How many expressions, calls and types a row is followed through.
const STEPS: usize = 8;

/// The tables of `sources`. The functions and the types that they name can be in any of these files.
pub(super) fn all(sources: &[(String, String)]) -> Vec<Hit> {
    let own: Vec<&(String, String)> = sources.iter().filter(|(path, _)| can_make_apps(path)).collect();
    let files = parallel::map(&own, |(path, src)| Code::of(path, src));
    let index = Index::of(&files);
    let order: Vec<usize> = (0..files.len()).collect();
    let tables = parallel::map(&order, |&file| (file, index.tables(file)));
    let tables: Vec<_> = tables.into_iter().filter(|(_, tables)| !tables.is_empty()).collect();
    if tables.is_empty() {
        return vec![];
    }
    let paths: Vec<String> = tables.iter().map(|(file, _)| files[*file].path.to_owned()).collect();
    let of_tests = kept_to_tests_in(&paths, sources);
    parallel::map(&tables, |(file, tables)| index.hits(*file, tables, of_tests.contains(files[*file].path))).concat()
}

/// The tables that the change since `base` brings in. `files` are the scanned files of the work tree.
pub(super) fn since(root: &Path, base: &str, files: &[String]) -> Result<Vec<Hit>, String> {
    let paths: BTreeSet<String> = changed_files(root, base)?.into_iter().filter(|path| can_make_apps(path)).collect();
    if paths.is_empty() {
        return Ok(vec![]);
    }
    let own: Vec<String> = files.iter().filter(|path| can_make_apps(path)).cloned().collect();
    let mut sources = read_all(root, &own)?;
    let hits = all(&sources);
    if hits.is_empty() {
        return Ok(hits);
    }
    sources.retain(|(path, _)| !paths.contains(path));
    let texts = texts_at(root, base, &paths.into_iter().collect::<Vec<_>>())?;
    let read_base = |path: &str| texts.get(path).cloned();
    let diff = line_diff(root, base)?;
    let hunks = Hunks::by_file(&diff);
    let mut changed = changed_in(root, &diff, &read_base, &|_, _| false);
    changed.extend(untracked(root)?.into_iter().map(|path| (path, None)));
    changed.retain(|path, _| can_make_apps(path));
    let moves = Moves::find(&changed, &hunks, &read_base, &|path| read_small(root, path));
    sources.extend(texts);
    let before = all(&sources);
    let was_there = |hit: &Hit| {
        let line = hunks.get(&hit.path).map_or(Some(hit.line), |hunks| hunks.base_line(hit.line));
        let origin = moves.origin(&hit.path, hit.line).or_else(|| line.map(|line| (hit.path.as_str(), (line, line))));
        origin.is_some_and(|(path, (first, last))| before.iter().any(|old| old.path == path && (first..=last).contains(&old.line)))
    };
    Ok(hits.into_iter().filter(|hit| !was_there(hit)).collect())
}

fn can_make_apps(path: &str) -> bool {
    CRATES.iter().any(|dir| path.starts_with(dir))
}

/// The masked code of a file, and what it declares.
struct Code<'a> {
    path: &'a str,
    src: &'a str,
    m: Vec<u8>,
    callables: Vec<Callable>,
    /// Each type with the types in it, and each function with the type that it gives. A function of an `impl` is
    /// `Type::function`.
    parts: Vec<(String, Vec<String>)>,
}

impl<'a> Code<'a> {
    fn of(path: &'a str, src: &'a str) -> Self {
        let m = mask(src);
        let callables = callables(&m);
        let mut parts = types(&m);
        parts.extend(aliases(&m));
        parts.extend(callables.iter().filter_map(|function| given(&m, function)));
        Code { path, src, m, callables, parts }
    }
}

/// The structs and the enums of `m`, each with the types of its fields.
fn types(m: &[u8]) -> Vec<(String, Vec<String>)> {
    let mut found: Vec<(String, Vec<String>)> = vec![];
    for (name, open) in declared(m) {
        let parts = fields(m, open).unwrap_or_default().into_iter().map(|field| norm(&m[field.ty.at..field.ty.end]));
        // The variants of an enum follow one another as `Kind::Variant`.
        let kind = name.split("::").next().unwrap_or_default();
        match found.last_mut().filter(|(last, _)| name.contains("::") && last == kind) {
            Some((_, of_enum)) => of_enum.extend(parts),
            None => found.push((kind.to_owned(), parts.collect())),
        }
    }
    found
}

/// The names that the `type` items of `m` give to types.
fn aliases(m: &[u8]) -> Vec<(String, Vec<String>)> {
    let alias = |at: usize| {
        let (from, to) = name_at(m, at + "type".len());
        let end = statement_end(m, to);
        let equals = to + m[to..end].iter().position(|&c| c == b'=')?;
        (from < to).then(|| (String::from_utf8_lossy(&m[from..to]).into_owned(), vec![norm(&m[equals + 1..end])]))
    };
    words(m, b"type", 0, m.len()).into_iter().filter_map(alias).collect()
}

/// The name of `function` with the type that it gives. `None` for a closure, a method and a function that gives nothing.
fn given(m: &[u8], function: &Callable) -> Option<(String, Vec<String>)> {
    if function.scope.is_some() || is_method(function) {
        return None;
    }
    let (_, close) = parameter_list(m, function)?;
    let open = function.body.0;
    let end = words(m, b"where", close, open).first().copied().unwrap_or(open);
    let ty = norm(&m[close + 1..end]);
    let ty = ty.strip_prefix("->")?;
    Some(match type_head(m, function.span.0) {
        Some(head) => {
            let kind = type_name(m, head);
            (format!("{kind}::{}", function.name), vec![ty.replace("Self", &kind)])
        }
        None => (function.name.clone(), vec![ty.to_owned()]),
    })
}

/// What the files declare, by name.
struct Index<'a> {
    files: &'a [Code<'a>],
    named: HashMap<&'a str, Vec<(usize, &'a [String])>>,
}

impl<'a> Index<'a> {
    fn of(files: &'a [Code<'a>]) -> Self {
        let mut named: HashMap<&str, Vec<(usize, &[String])>> = HashMap::new();
        for (at, file) in files.iter().enumerate() {
            for (name, types) in &file.parts {
                named.entry(name.as_str()).or_default().push((at, types.as_slice()));
            }
        }
        Index { files, named }
    }

    /// The hits for `tables`, the tables of the file, less the ones that a comment allows. All code of the file is test code
    /// when it is `test_only`, and otherwise only its tests are.
    fn hits(&self, file: usize, tables: &[(usize, usize)], test_only: bool) -> Vec<Hit> {
        let Code { path, src, .. } = &self.files[file];
        let file = File::new(path, src);
        let allowed = allows(src, &file.m);
        let note = |rows: usize| format!("{rows} rows take the stack space of a whole `{APP}` each");
        let tables = tables.iter().copied().filter(|&(at, _)| test_only || in_regions(&file.regions, at));
        let hits = tables.map(|(at, rows)| file.hit(at, Rule::AppTable, file.test_at(at), note(rows)));
        hits.filter(|hit| !is_allowed(&allowed, hit.rule, hit.first, hit.line)).collect()
    }

    /// Where each list starts that has room for an app in more than [`MOST`] rows, and the number of these rows.
    fn tables(&self, file: usize) -> Vec<(usize, usize)> {
        let m = self.files[file].m.as_slice();
        let lists = (0..m.len()).filter(|&at| m[at] == b'[').filter_map(|open| Some((open, split_args(m, open + 1, matching(m, open)?))));
        lists.filter(|(_, rows)| rows.len() > MOST).map(|(open, rows)| (open, self.with_room(file, &rows))).filter(|&(_, rows)| rows > MOST).collect()
    }

    /// How many of `rows`, the values of one list, have room for an app. They have one type, so all of them have it when one
    /// holds an app.
    fn with_room(&self, file: usize, rows: &[Span]) -> usize {
        if rows.iter().any(|&row| self.keeps(file, row, false, STEPS)) {
            return rows.len();
        }
        rows.iter().filter(|&&row| self.keeps(file, row, true, STEPS)).count()
    }

    /// Whether the value of the expression at `span` has an app in its own memory. With `behind`, an app that the expression
    /// makes behind a `&` counts too: it stays in a place of its own there.
    fn keeps(&self, file: usize, span: Span, behind: bool, steps: usize) -> bool {
        let Code { m, callables, .. } = &self.files[file];
        let (from, to) = block_tail(m, span.0, span.1);
        if from == to || steps == 0 {
            return false;
        }
        let steps = steps - 1;
        if m[from] == b'&' {
            // A name there is a local, whose app is outside the list.
            let value = unborrowed(m, (from, to));
            return behind && !m[value.0..value.1].iter().all(|&c| is_ident(c)) && self.keeps(file, value, true, steps);
        }
        let end = from + m[from..to].iter().take_while(|&&c| is_ident(c) || c == b':').count();
        let path = String::from_utf8_lossy(&m[from..end]);
        let name = path.rsplit(':').next().unwrap_or_default();
        let is_lowercase = name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_');
        if end == to {
            let value = if is_lowercase { source(m, callables, &path, from) } else { None };
            return matches!(value, Some(Source::Let(value)) if self.keeps(file, value, false, steps));
        }
        let open = skip_ws(m, end);
        if matching(m, open) != Some(to - 1) {
            return false;
        }
        if is_lowercase {
            return m[open] == b'(' && self.gives(file, &path, from, steps);
        }
        // A tuple, an array, or a struct or a variant with its fields.
        split_args(m, open + 1, to - 1).into_iter().any(|(at, end)| self.keeps(file, (value_start(m, (at, end)), end), behind, steps))
    }

    /// Whether the call of `path` at `at` gives a value with an app in its own memory.
    fn gives(&self, file: usize, path: &str, at: usize, steps: usize) -> bool {
        let Code { m, callables, .. } = &self.files[file];
        let Some((before, name)) = path.rsplit_once("::") else {
            return match binding(m, callables, path, at) {
                Some((_, Some(Source::Let(value)))) => closure_body(m, value).is_some_and(|from| self.keeps(file, (from, value.1), false, steps)),
                Some(_) => false,
                None => self.names_app(file, path, steps),
            };
        };
        let kind = before.rsplit(':').next().unwrap_or_default();
        let of_type = kind.starts_with(|c: char| c.is_ascii_uppercase());
        self.names_app(file, &if of_type { format!("{kind}::{name}") } else { name.to_owned() }, steps)
    }

    /// Whether the files nearest to `file` that declare `name` all give it an app: in the type of this name, or in what
    /// the function gives.
    fn names_app(&self, file: usize, name: &str, steps: usize) -> bool {
        if steps == 0 {
            return false;
        }
        let declared = self.named.get(name).map(Vec::as_slice).unwrap_or_default();
        let near = |of: usize| shared_start(self.files[file].path, self.files[of].path);
        let Some(nearest) = declared.iter().map(|&(of, _)| near(of)).max() else { return false };
        let mut nearest = declared.iter().filter(|&&(of, _)| near(of) == nearest);
        nearest.all(|&(of, types)| types.iter().any(|ty| self.holds(of, ty, steps - 1)))
    }

    /// Whether a value of the type `ty`, which `file` writes, has an app in its own memory.
    fn holds(&self, file: usize, ty: &str, steps: usize) -> bool {
        let any = |list: &str| param_spans(list.as_bytes(), (0, list.len())).into_iter().any(|(from, to)| self.holds(file, &list[from..to], steps));
        if let Some(parts) = ty.strip_prefix('(').and_then(|ty| ty.strip_suffix(')')) {
            return any(parts);
        }
        if let Some(items) = ty.strip_prefix('[').and_then(|ty| ty.strip_suffix(']')) {
            return any(items.rsplit_once(';').map_or(items, |(item, _)| item));
        }
        let (path, arguments) = ty.strip_suffix('>').and_then(|ty| ty.split_once('<')).unwrap_or((ty, ""));
        let name = path.rsplit(':').next().unwrap_or_default();
        path.bytes().all(|c| is_ident(c) || c == b':')
            && (name == APP || (IN_PLACE.contains(&name) && any(arguments)) || self.names_app(file, name, steps))
    }
}

/// Where the value of a field starts after its name, as in `app: app()`, or the start of `span` without one.
fn value_start(m: &[u8], (from, to): Span) -> usize {
    let (_, end) = name_at(m, from);
    let colon = skip_ws(m, end);
    if colon < to && m[colon] == b':' && m.get(colon + 1) != Some(&b':') { colon + 1 } else { from }
}

/// How many parts two paths have in common at their start.
fn shared_start(a: &str, b: &str) -> usize {
    a.split('/').zip(b.split('/')).take_while(|(a, b)| a == b).count()
}

#[cfg(test)]
mod tests {
    use super::super::{finish, git, is_scanned, places};
    use super::*;

    const TESTS: &str = "crates/ui-egui/src/panels/tests.rs";

    /// What the tables of the tests call, on 29 lines.
    const MADE: &str = "\
type Make = fn() -> VectorcraftApp;
struct Row {
    name: &'static str,
    app: VectorcraftApp,
}
struct Panel {
    app: Rc<RefCell<VectorcraftApp>>,
}
enum Kind {
    Closed,
    Open(u8, VectorcraftApp),
}
fn app() -> VectorcraftApp {
    make()
}
fn two() -> (Value, VectorcraftApp) {
    (json!(1), app())
}
impl Row {
    fn of(name: &'static str) -> Self {
        Row { name, app: app() }
    }
}
impl Panel {
    fn of(app: VectorcraftApp) -> Self {
        Panel { app: Rc::new(RefCell::new(app)) }
    }
}

";

    /// A test on line 30 that has the statements `before` and a loop over `list`.
    fn table(before: &str, list: &str) -> String {
        format!("{MADE}#[test]\nfn every_case() {{\n{before}    for case in {list} {{\n        check(case);\n    }}\n}}\n")
    }

    fn found(files: &[(&str, &str)]) -> Vec<Hit> {
        all(&files.iter().map(|(path, src)| ((*path).to_owned(), (*src).to_owned())).collect::<Vec<_>>())
    }

    /// The note of each table in `src`.
    fn notes(src: &str) -> Vec<String> {
        found(&[(TESTS, src)]).into_iter().map(|hit| hit.note).collect()
    }

    #[test]
    fn a_table_with_an_app_in_more_than_two_rows_is_reported() {
        let hits = found(&[(TESTS, &table("", "[(\"a\", app()), (\"b\", app()), (\"c\", app())]"))]);
        assert_eq!(places(&hits), [(TESTS, 32)]);
        assert_eq!(hits[0].test, "every_case");
        let opened = "    let opened = || {\n        let mut app = app();\n        app.open();\n        app\n    };\n";
        let one = "    let one = |n: u8| (n, app());\n    let other = move |n| one(n);\n";
        let locals = "    let plain = app();\n    let mut opened: VectorcraftApp = app();\n    opened.open();\n    let last = two();\n";
        for (case, before, list) in [
            ("the app is the row", "", "[app(), app(), app()]"),
            ("a function gives a tuple", "", "[(\"a\", two()), (\"b\", two()), (\"c\", two())]"),
            ("a vec!", "", "vec![(1, app(), 2), (2, app(), 3), (3, app(), 4)]"),
            ("a closure", opened, "[opened(), opened(), opened()]"),
            ("a closure calls another one", one, "[one(1), other(2), other(3)]"),
            ("locals", locals, "[(1, plain), (2, opened), (3, last)]"),
            ("a struct", "", "[Row { name: \"a\", app: app() }, Row::of(\"b\"), super::Row::of(\"c\")]"),
            ("a variant", "", "[Kind::Open(1, app()), Kind::Open(2, app()), Kind::Open(3, app())]"),
            ("an option", "", "[(1, Some(app())), (2, Some(app())), (3, Some(app()))]"),
            ("a block and parentheses", "", "[{ let mut app = app(); app.open(); app }, (app()), app()]"),
            ("a value behind a reference", "", "[&app(), &mut app(), &app()]"),
            ("lists in a list", "", "[[app(), app()], [app(), app()], [app(), app()]]"),
        ] {
            assert_eq!(notes(&table(before, list)), ["3 rows take the stack space of a whole `VectorcraftApp` each"], "{case}");
        }
    }

    #[test]
    fn a_row_has_room_for_an_app_when_another_row_holds_one() {
        let one = "    let one = app();\n";
        for (case, list, rows) in [
            ("rows without an app", "[(1, None), (2, Some(app())), (3, None), (4, None)]", 4),
            ("rows that take an app from elsewhere", "[app(), rig.app, rig.take(), if two { left } else { right }, rigs[0].app]", 5),
            ("apps behind references", "[(1, &app()), (2, &one), (3, &app()), (4, &app()), (5, &one)]", 3),
            ("an app beside references", "[(&one, app()), (&one, rig.take()), (&app(), rig.take())]", 3),
        ] {
            assert_eq!(notes(&table(one, list)), [format!("{rows} rows take the stack space of a whole `VectorcraftApp` each")], "{case}");
        }
    }

    #[test]
    fn a_table_that_keeps_no_app_in_its_rows_is_not_reported() {
        let one = "    let one = app();\n    let shown = &app();\n";
        let numbers = "    let app = |n: u8| n;\n    let n = 5;\n";
        for (case, before, list) in [
            ("two rows", "", "[(\"a\", app()), (\"b\", app())]"),
            ("two rows of four behind a reference", one, "[&app(), &one, &app(), &one]"),
            ("functions", "", "[(\"a\", app as Make), (\"b\", app), (\"c\", || app())]"),
            ("a box", "", "[Box::new(app()), Box::new(app()), Box::new(app())]"),
            ("a struct that keeps its app in an Rc", "", "[Panel::of(app()), Panel::of(app()), Panel::of(app())]"),
            ("references to a local", one, "[&one, &one, &one]"),
            ("a local that is a reference", one, "[shown, shown, shown]"),
            ("what a method of an app gives", "", "[app().title(), app().title(), app().title()]"),
            ("what a function makes of an app", "", "[title(app()), title(app()), title(app())]"),
            ("a closure with the name of the function", numbers, "[app(1), app(n), app(3)]"),
            ("other values", numbers, "[(n, \"app()\"), (4, \"b\"), (-1, \"c\")]"),
        ] {
            assert_eq!(notes(&table(before, list)), [""; 0], "{case}");
        }
    }

    #[test]
    fn the_type_of_a_function_tells_whether_it_gives_an_app() {
        let reported = |ty: &str| {
            let types = "type Both = (u8, VectorcraftApp);\nstruct Held(RefCell<Both>);\nenum Shown {\n    Nothing,\n    One { app: Held },\n    Name(String),\n}\nstruct Kept {\n    app: Box<VectorcraftApp>,\n}\n";
            notes(&format!("{types}fn made() -> {ty} {{\n    make()\n}}\nfn t() {{\n    check([made(), made(), made()]);\n}}\n")).len()
        };
        for ty in [
            "VectorcraftApp",
            "crate::VectorcraftApp",
            "(u8, VectorcraftApp)",
            "[VectorcraftApp; 2]",
            "Option<VectorcraftApp>",
            "Result<(VectorcraftApp, u8), String>",
            "Both",
            "super::Held",
            "Shown",
        ] {
            assert_eq!(reported(ty), 1, "{ty}");
        }
        for ty in ["&VectorcraftApp", "Box<VectorcraftApp>", "Vec<VectorcraftApp>", "Kept", "fn() -> VectorcraftApp", "Unknown", "Result<u8, String>"]
        {
            assert_eq!(reported(ty), 0, "{ty}");
        }
    }

    #[test]
    fn a_row_is_followed_through_a_number_of_steps() {
        // Each tuple is a step, and the call of `app` takes two.
        for (tuples, count) in [(STEPS - 3, 1), (STEPS - 2, 1), (STEPS - 1, 0)] {
            let row = format!("{}app(){}", "(".repeat(tuples), ",)".repeat(tuples));
            assert_eq!(notes(&table("", &format!("[{row}, {row}, {row}]"))).len(), count, "{tuples} tuples");
        }
        let types = "struct Linked {\n    next: other::Linked,\n}\nfn linked() -> Linked {\n    make()\n}\n";
        let linked = format!("{types}fn t() {{\n    check([linked(), linked(), linked()]);\n}}\n");
        assert_eq!(notes(&linked), [""; 0], "the name of the type leads back to the type");
    }

    #[test]
    fn a_name_has_the_meaning_of_the_nearest_folder() {
        let lib = "crates/ui-egui/src/lib.rs";
        let (fill, stroke) = ("crates/ui-egui/src/panels/fill.rs", "crates/ui-egui/src/panels/stroke.rs");
        let app = "impl VectorcraftApp {\n    pub fn new() -> Self {\n        make()\n    }\n}\npub fn made() -> VectorcraftApp {\n    VectorcraftApp::new()\n}\n";
        let number = "pub fn made() -> u8 {\n    1\n}\n";
        let list = "fn t() {\n    check([made(), super::made(), made()]);\n}\n";
        for (case, files, count) in [
            ("no file declares it", vec![], 0),
            ("another folder", vec![(lib, app)], 1),
            ("a nearer file gives a number", vec![(lib, app), (fill, number)], 0),
            ("a nearer file gives an app", vec![(lib, number), (fill, app)], 1),
            ("two files of the folder differ", vec![(fill, app), (stroke, number)], 0),
            ("two files of the folder agree", vec![(fill, app), (stroke, app)], 1),
        ] {
            assert_eq!(found(&[&[(TESTS, list)][..], &files].concat()).len(), count, "{case}");
        }
        let list = "fn t() {\n    check([VectorcraftApp::new(), VectorcraftApp::new(), VectorcraftApp::new()]);\n}\n";
        assert_eq!(found(&[(TESTS, list), (lib, app)]).len(), 1);
        assert!(found(&[(TESTS, list), (lib, number)]).is_empty());
    }

    #[test]
    fn the_test_code_of_the_interface_and_the_apps_is_read() {
        let list = table("", "[app(), app(), app()]");
        let shipped = list.replace("#[test]\n", "");
        for (path, src, count) in [
            (TESTS, &list, 1),
            (TESTS, &shipped, 1),
            ("crates/ui-dialogs/src/lib.rs", &list, 1),
            ("crates/ui-dialogs/src/lib.rs", &shipped, 0),
            ("apps/vectorcraft/src/main.rs", &list, 1),
            ("crates/engine/src/tests.rs", &list, 0),
        ] {
            assert_eq!(found(&[(path, src)]).len(), count, "{path}");
        }
        let allowed = list.replace("    for case", "    // test-lint: allow app-table the thread has a stack of 16 MB\n    for case");
        assert_eq!(places(&found(&[(TESTS, &allowed)])), []);
    }

    #[test]
    fn a_table_in_a_module_that_only_test_builds_load_is_reported() {
        let lib = "crates/ui-egui/src/lib.rs";
        let fixture = "crates/ui-egui/src/fixture.rs";
        let src = "fn app() -> VectorcraftApp { make() }\nfn fixture() {\n    check([app(), app(), app()]);\n}\n";
        assert_eq!(places(&found(&[(lib, "#[cfg(test)]\nmod fixture;\n"), (fixture, src)])), [(fixture, 3)]);
        assert!(found(&[(lib, "mod fixture;\n"), (fixture, src)]).is_empty());
    }

    #[test]
    fn the_change_is_read_from_git() {
        let repo = tempfile::Builder::new().prefix("test-lint-app-table-").tempdir().unwrap();
        let root = repo.path();
        let write = |path: &str, src: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, src).unwrap();
        };
        // The base has a table of apps, and a table of numbers that a function in another file gives.
        let old = table("", "[app(), app(), app()]");
        let (level, levels) = ("crates/ui-egui/src/level.rs", "crates/ui-egui/src/level/tests.rs");
        let gives = |ty: &str| format!("pub fn level(n: u8) -> {ty} {{\n    make(n)\n}}\n");
        write(TESTS, &old);
        write(level, &gives("u8"));
        write(levels, "fn t() {\n    check([level(1), level(2), level(3)]);\n}\n");
        git(root, &["init", "--quiet"]).unwrap();
        git(root, &["add", "-A"]).unwrap();
        let base = git(root, &["write-tree"]).unwrap();
        let found = || {
            let files: Vec<String> = crate::repo_files(root).unwrap().into_iter().filter(|path| is_scanned(path)).collect();
            since(root, &base, &files).unwrap()
        };
        assert_eq!(places(&found()), [], "nothing changed");
        write(TESTS, &format!("// The tables of the panels.\n{old}"));
        assert_eq!(places(&found()), [], "the table of the base is on another line");

        write(level, &gives("VectorcraftApp"));
        let hits = found();
        assert_eq!(places(&hits), [(levels, 2)], "the change is in another file");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("app-table: put a function in each row"), "{failed}");

        write(level, &gives("u8"));
        let added = "crates/ui-egui/src/new/tests.rs";
        write(added, &old);
        assert_eq!(places(&found()), [(added, 32)], "a copy in a new file");
        std::fs::remove_file(root.join(TESTS)).unwrap();
        assert_eq!(places(&found()), [], "the table moved to the new file");
        write(added, &old.replace("every_case() {\n", "every_case() {\n    check([app(), app(), app()]);\n"));
        assert_eq!(places(&found()), [(added, 32)], "a table beside the one that moved");
    }
}
