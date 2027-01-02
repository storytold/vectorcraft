//! The `app-table` rule: a table in which more than two rows have room for a whole app.
//!
//! `for (case, app) in [("a line", line()), ("a path", path()), ("a group", group())]` makes every app before the
//! first round of the loop. In a debug build the stack has a place for the app of each row, and the array and its
//! iterator have one more place for each of them. The state of an app takes up to 96 KB and the thread of a test has a
//! stack of 2 MB, so a long table ends the run with a stack overflow.
//!
//! The rule reads the test code in the crates of the interface and of the apps, including modules that only test builds
//! load and files that only test code includes. A row holds an app when a function or a closure with a name gives it one,
//! also inside a tuple, an array, a struct or a variant, and when it takes one from a local. The declarations of the
//! functions and of the types decide this, in every file of these crates.
//!
//! A name has the meaning that the innermost block around it gives it, by a declaration or an import. The code that an
//! `include!` takes counts as written at its place. When the file has a `use super::*`, a name that it does not give a
//! meaning is looked for in the modules above it. For an import, a path, and a name without a meaning there, the rule takes
//! every item of that name outside functions, and each of them has to give an app.
//!
//! All rows of a table have one type. When one of them holds an app, every other row has room for one too: a `None`
//! beside a `Some(app())`, and a row that the rule cannot read. An app that a row makes behind a `&`, as in `&app()`,
//! counts for that row alone.
//!
//! These are not reported: a row with a function or a closure that makes the app, an app behind a pointer
//! (`Box::new(app())`, or a struct that keeps it in an `Rc`), a table that takes its apps only from methods, fields, an
//! `if`, a `match` or a pattern, and a table that `map` or `from_fn` makes.
//!
//! A table counts in a change when no table of the base stands for it. That is one with as many such rows on that line, or
//! on the line that the code had before it moved, or one with the same text in the same file, as after a move to another
//! function. A table of the base stands for one table only, so a copy counts, also when the table itself moved to another
//! file. A table that the change does not touch counts too when one of its functions starts to give an app.

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use super::flow::{Callable, Source, Span, binding, callables, closure_body, destructured, is_method, source, type_name, unborrowed};
use super::loaded::{included, module_files};
use super::moved_code::{Hunks, Moves};
use super::name_scopes::binders;
use super::reach::param_spans;
use super::removed_message::kept_to_tests_in;
use super::shared_process::{type_head, use_tree};
use super::thread_spawn::parameter_list;
use super::types::{declared, fields};
use super::{
    File, Hit, Rule, allows, block_tail, changed_files, changed_in, crate_of, in_regions, inline_module_name, is_allowed, is_ident, line_diff, mask,
    matching, module_parent, name_at, norm, norm_outside_literals, parallel, read_all, read_small, skip_ws, split_args, statement_end, texts_at,
    untracked, words,
};

/// The crates that make whole apps: the ones of the interface, and the apps.
const CRATES: [&str; 2] = ["crates/ui-", "apps/"];

/// The crates of the interface in the path of an import.
const INTERFACE: &str = "vectorcraft_ui_";

/// The type of a whole app.
const APP: &str = "VectorcraftApp";

/// Types that have their value in their own memory.
const IN_PLACE: [&str; 6] = ["Cell", "Harness", "Mutex", "Option", "RefCell", "Result"];

/// The most rows with room for an app that a table can have.
const MOST: usize = 2;

/// How many expressions, calls and types a row is followed through.
const STEPS: usize = 8;

/// How many modules a name is followed out of.
const MODULES: usize = 16;

/// The tables of `sources`. The functions and the types that they name can be in any of these files.
pub(super) fn all(sources: &[(String, String)]) -> Vec<Hit> {
    counted(sources).into_iter().map(|table| table.hit).collect()
}

/// A table with room for an app in more than [`MOST`] rows.
#[derive(Clone)]
struct Table {
    hit: Hit,
    /// How many of its rows have room for an app.
    rows: usize,
    /// Its code, without the spaces, the line breaks and the last commas of lists.
    text: String,
}

impl Table {
    /// Which of `tables`, the ones of the base, can be this table: first the ones on the lines `origin` of a file, then the
    /// ones in its own file with its text. Each of them has room for an app in at least as many rows.
    fn at_base(&self, tables: &[Table], origin: Option<(&str, Span)>) -> (Vec<usize>, Vec<usize>) {
        let on_lines = |old: &Table| {
            origin.is_some_and(|(path, (first, last))| old.hit.path == path && (first..=last).contains(&old.hit.line)) && old.rows >= self.rows
        };
        let is_alike = |old: &Table| old.hit.path == self.hit.path && old.text == self.text && old.rows >= self.rows;
        let found = |is: &dyn Fn(&Table) -> bool| (0..tables.len()).filter(|&at| is(&tables[at])).collect();
        (found(&on_lines), found(&is_alike))
    }
}

/// The table of the base that stands for each table of the work tree, by index. `can_be` has the ones that can stand for
/// each, of the `count` at the base, and each of these stands for one table. `order` lists the tables of the work tree. One
/// that got a table of the base keeps it, or gets another one, when a later table asks.
fn paired(order: impl IntoIterator<Item = usize>, can_be: &[Vec<usize>], count: usize) -> Vec<Option<usize>> {
    let (mut old_of, mut new_of) = (vec![None; can_be.len()], vec![None; count]);
    for new in order {
        // The tables of the base that were asked for, each with the table that gets it when it is free.
        let mut asked: HashMap<usize, usize> = HashMap::new();
        let mut open = vec![new];
        let mut free: Option<usize> = None;
        while let (None, Some(asks)) = (free, open.pop()) {
            for &old in &can_be[asks] {
                if let Entry::Vacant(place) = asked.entry(old) {
                    place.insert(asks);
                    match new_of[old] {
                        Some(holder) => open.push(holder),
                        None => free = Some(old),
                    }
                }
            }
        }
        while let Some(old) = free {
            let gets = asked[&old];
            new_of[old] = Some(gets);
            // The one that it had goes to the table that asked for it.
            free = old_of[gets].replace(old);
        }
    }
    old_of
}

/// The tables of [`all`].
fn counted(sources: &[(String, String)]) -> Vec<Table> {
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
    let hits = counted(&sources);
    if hits.is_empty() {
        return Ok(vec![]);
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
    let before = counted(&sources);
    let (mut can_be, mut order) = (vec![], vec![]);
    for (new, table) in hits.iter().enumerate() {
        let hit = &table.hit;
        let moved = moves.origin(&hit.path, hit.line);
        let line = hunks.get(&hit.path).map_or(Some(hit.line), |hunks| hunks.base_line(hit.line));
        let (on_lines, alike) = table.at_base(&before, moved.or_else(|| line.map(|line| (hit.path.as_str(), (line, line)))));
        // A table whose whole function moved comes first, then one on its old line, then one that is only alike.
        order.push((on_lines.is_empty(), moved.is_none(), new));
        can_be.push([on_lines, alike].concat());
    }
    order.sort_unstable();
    let old_of = paired(order.into_iter().map(|(.., new)| new), &can_be, before.len());
    Ok(hits.into_iter().zip(old_of).filter(|(_, old)| old.is_none()).map(|(table, _)| table.hit).collect())
}

fn can_make_apps(path: &str) -> bool {
    CRATES.iter().any(|dir| path.starts_with(dir))
}

/// An item of a file: where it starts, its name, and the types that it has or gives.
type Item = (usize, String, Vec<String>);

/// The meanings of each name of a file, each with the block that it holds for.
type Names<'a> = HashMap<&'a str, Vec<(Span, Meaning<'a>)>>;

/// The masked code of a file, and the names in it.
struct Code<'a> {
    path: &'a str,
    src: &'a str,
    m: Vec<u8>,
    callables: Vec<Callable>,
    parts: Vec<Part>,
    imports: Vec<Import>,
    /// Each `include!`: its place, the innermost block around it, and the file that it takes.
    included: Vec<(usize, Span, String)>,
    /// The place of each `mod name;`, and a file that it can load.
    modules: Vec<(usize, String)>,
}

/// A type with the types in it, or a function with the type that it gives.
struct Part {
    /// `Type::function` for a function of an `impl`.
    name: String,
    types: Vec<String>,
    /// Where the item starts.
    at: usize,
    /// The innermost block around the item.
    block: Span,
}

/// A name that a `use` brings in. `*` is every name of a module.
struct Import {
    name: String,
    /// What the name stands for.
    path: Vec<String>,
    /// Whether it can be an item of these crates.
    is_own: bool,
    /// The innermost block around the `use`.
    block: Span,
}

/// What a name stands for.
#[derive(Clone, Copy)]
enum Meaning<'a> {
    /// An item, with the file that declares it.
    Item(usize, &'a Part),
    Import(&'a Import),
}

impl<'a> Code<'a> {
    fn of(path: &'a str, src: &'a str) -> Self {
        let m = mask(src);
        let (callables, blocks) = (callables(&m), blocks(&m));
        let items = types(&m).into_iter().chain(aliases(&m)).chain(callables.iter().filter_map(|function| given(&m, function)));
        let parts = items.map(|(at, name, types)| Part { name, types, at, block: block_around(&blocks, at) }).collect();
        let imports = imports(&m, &blocks);
        let included =
            included(path, &crate_of(path), src, &m).into_iter().map(|load| (load.at, block_around(&blocks, load.at), load.file)).collect();
        let modules = module_files(path, src, &m).into_iter().map(|load| (load.at, load.file)).collect();
        Code { path, src, m, callables, parts, imports, included, modules }
    }

    /// Whether the code of the file can use every name of the module above it: a `use super::*` outside its blocks.
    fn sees_above(&self) -> bool {
        self.imports.iter().any(|import| import.name == "*" && import.path == ["super"] && import.block.0 == 0)
    }
}

/// The blocks of `m`, in the order of their `{`. One that does not close ends with the file.
fn blocks(m: &[u8]) -> Vec<Span> {
    let mut found: Vec<Span> = vec![];
    let mut open: Vec<usize> = vec![];
    for (at, &c) in m.iter().enumerate() {
        if c == b'{' {
            open.push(found.len());
            found.push((at, m.len()));
        } else if c == b'}'
            && let Some(block) = open.pop()
        {
            found[block].1 = at;
        }
    }
    found
}

/// The innermost of `blocks` around `at`, or the whole file.
fn block_around(blocks: &[Span], at: usize) -> Span {
    let before = blocks.partition_point(|&(open, _)| open < at);
    blocks[..before].iter().rfind(|&&(_, close)| at < close).copied().unwrap_or((0, usize::MAX))
}

/// Whether only the code in the block can name what it declares: the block of a function, and not a module or the whole file.
fn is_closed(m: &[u8], (open, _): Span) -> bool {
    open > 0 && inline_module_name(&m[..open]).is_none()
}

/// The names that the `use` items of `m` bring in. `blocks` are its blocks.
fn imports(m: &[u8], blocks: &[Span]) -> Vec<Import> {
    let declared: BTreeSet<&[u8]> =
        words(m, b"mod", 0, m.len()).into_iter().map(|at| name_at(m, at + "mod".len())).map(|(from, to)| &m[from..to]).collect();
    let is_own =
        |first: &String| matches!(first.as_str(), "crate" | "self" | "super") || first.starts_with(INTERFACE) || declared.contains(first.as_bytes());
    let mut found = vec![];
    for at in words(m, b"use", 0, m.len()) {
        let mut names = vec![];
        use_tree(m, (at + "use".len(), statement_end(m, at)), &[], &mut names);
        let block = block_around(blocks, at);
        found.extend(names.into_iter().map(|(name, path)| Import { is_own: path.first().is_some_and(is_own), name, path, block }));
    }
    found
}

/// The structs and the enums of `m`, each with the types of its fields.
fn types(m: &[u8]) -> Vec<Item> {
    let mut found: Vec<Item> = vec![];
    for keyword in [b"struct".as_slice(), b"enum".as_slice()] {
        for at in words(m, keyword, 0, m.len()) {
            let (from, to) = name_at(m, at + keyword.len());
            found.push((at, String::from_utf8_lossy(&m[from..to]).into_owned(), vec![]));
        }
    }
    found.sort_unstable();
    for (_, open) in declared(m) {
        let types = fields(m, open).unwrap_or_default().into_iter().map(|field| norm(&m[field.ty.at..field.ty.end]));
        // The fields are the ones of the last type that starts before them.
        if let Some((.., own)) = found.iter_mut().rfind(|(at, ..)| *at < open) {
            own.extend(types);
        }
    }
    found
}

/// The names that the `type` items of `m` give to types.
fn aliases(m: &[u8]) -> Vec<Item> {
    let alias = |at: usize| {
        let (from, to) = name_at(m, at + "type".len());
        let end = statement_end(m, to);
        let equals = to + m[to..end].iter().position(|&c| c == b'=')?;
        (from < to).then(|| (at, String::from_utf8_lossy(&m[from..to]).into_owned(), vec![norm(&m[equals + 1..end])]))
    };
    words(m, b"type", 0, m.len()).into_iter().filter_map(alias).collect()
}

/// The name of `function` with the type that it gives. `None` for a closure, a method and a function that gives nothing.
fn given(m: &[u8], function: &Callable) -> Option<Item> {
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
            (head.0, format!("{kind}::{}", function.name), vec![ty.replace("Self", &kind)])
        }
        None => (function.span.0, function.name.clone(), vec![ty.to_owned()]),
    })
}

/// What the names in the files mean.
struct Index<'a> {
    files: &'a [Code<'a>],
    /// The names of each file.
    named: Vec<Names<'a>>,
    /// The items outside functions by name, each with the file that declares it.
    open: HashMap<&'a str, Vec<(usize, &'a Part)>>,
    /// For each file, the places whose names its code can use too, each with its file: every `include!` of the file, or every
    /// `mod` that loads it. Without one of these, it is the start of the files that can hold the module above it.
    outer: Vec<Vec<(usize, usize)>>,
}

impl<'a> Index<'a> {
    fn of(files: &'a [Code<'a>]) -> Self {
        let by_path: HashMap<&str, usize> = files.iter().enumerate().map(|(at, file)| (file.path, at)).collect();
        let mut index = Index { files, named: vec![HashMap::new(); files.len()], open: HashMap::new(), outer: vec![vec![]; files.len()] };
        let mut loaded: Vec<Vec<(usize, usize)>> = vec![vec![]; files.len()];
        for (file, code) in files.iter().enumerate() {
            for part in code.parts.iter().filter(|part| !is_closed(&code.m, part.block)) {
                index.open.entry(part.name.as_str()).or_default().push((file, part));
            }
            index.add(file, file, None);
            for (at, block, path) in &code.included {
                if let Some(&of) = by_path.get(path.as_str()) {
                    index.outer[of].push((file, *at));
                    index.add(file, of, Some(*block));
                }
            }
            for (at, path) in &code.modules {
                if let Some(&of) = by_path.get(path.as_str()) {
                    loaded[of].push((file, *at));
                }
            }
        }
        for (file, (code, places)) in files.iter().zip(loaded).enumerate() {
            if index.outer[file].is_empty() && code.sees_above() {
                index.outer[file] =
                    if places.is_empty() { above(code.path, &by_path).into_iter().map(|parent| (parent, 0)).collect() } else { places };
            }
        }
        index
    }

    /// Adds the names of the file `of` to the ones of `file`. When an `include!` in the block `included` takes the file, these
    /// are its names outside its blocks, and they hold for `included`.
    fn add(&mut self, file: usize, of: usize, included: Option<Span>) {
        let code = &self.files[of];
        let held_by = |block: Span| match included {
            Some(around) => (block.0 == 0).then_some(around),
            None => Some(block),
        };
        let names = &mut self.named[file];
        for part in &code.parts {
            if let Some(block) = held_by(part.block) {
                names.entry(part.name.as_str()).or_default().push((block, Meaning::Item(of, part)));
            }
        }
        for import in &code.imports {
            if let Some(block) = held_by(import.block) {
                names.entry(import.name.as_str()).or_default().push((block, Meaning::Import(import)));
            }
        }
    }

    /// The hits for `tables`, the tables of the file, less the ones that a comment allows. All code of the file is test code
    /// when it is `test_only`, and otherwise only its tests are.
    fn hits(&self, file: usize, tables: &[(usize, usize)], test_only: bool) -> Vec<Table> {
        let Code { path, src, .. } = &self.files[file];
        let file = File::new(path, src);
        let allowed = allows(src, &file.m);
        let note = |rows: usize| format!("{rows} rows take the stack space of a whole `{APP}` each");
        let tables = tables.iter().copied().filter(|&(at, _)| test_only || in_regions(&file.regions, at));
        let text = |at: usize| {
            let code = norm_outside_literals(&src.as_bytes()[at..=matching(&file.m, at).unwrap_or(at)]);
            [",]", ",)", ",}"].into_iter().fold(code, |code, end| code.replace(end, &end[1..]))
        };
        let hits = tables.map(|(at, rows)| Table { hit: file.hit(at, Rule::AppTable, file.test_at(at), note(rows)), rows, text: text(at) });
        hits.filter(|Table { hit, .. }| !is_allowed(&allowed, hit.rule, hit.first, hit.line)).collect()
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
            let Some(Source::Let(value)) = value else { return false };
            // A name in the pattern of a `let` or of an assignment gets its value there.
            let is_set = || binders(m).let_declares(path.as_bytes(), from) || destructured(m, (from, to)).is_some();
            return self.keeps(file, value, false, steps) && !is_set();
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
        let local = if path.contains("::") { None } else { binding(m, callables, path, at) };
        match local {
            Some((_, Some(Source::Let(value)))) => closure_body(m, value).is_some_and(|from| self.keeps(file, (from, value.1), false, steps)),
            Some(_) => false,
            None => self.names_app(file, at, path, steps),
        }
    }

    /// Whether everything that `path`, a name or a path at `at` in `file`, can stand for has an app in its own memory: a type,
    /// or what a function gives.
    fn names_app(&self, file: usize, at: usize, path: &str, steps: usize) -> bool {
        if steps == 0 {
            return false;
        }
        let (before, last) = path.rsplit_once("::").unwrap_or(("", path));
        let kind = before.rsplit("::").next().unwrap_or_default();
        let of_type = kind.starts_with(|c: char| c.is_ascii_uppercase());
        let head = if of_type { kind } else { last };
        let full = |head: &str| if of_type { format!("{head}::{last}") } else { head.to_owned() };
        let has_app = |&(of, part): &(usize, &Part)| part.types.iter().any(|ty| self.holds(of, part.at, ty, steps - 1));
        let every = |name: &str| self.open.get(name).is_some_and(|items| items.iter().all(has_app));
        let name = full(head);
        let mut places = if name == path { vec![(file, at)] } else { vec![] };
        for _ in 0..MODULES {
            let found: Vec<Meaning> = places.iter().flat_map(|&(file, at)| self.innermost(file, at, &name, head)).collect();
            if !found.is_empty() {
                return found.into_iter().all(|meaning| match meaning {
                    Meaning::Item(of, part) => has_app(&(of, part)),
                    Meaning::Import(import) => import.is_own && import.path.last().is_some_and(|item| every(&full(item))),
                });
            }
            places = places.iter().flat_map(|&(file, _)| self.outer[file].iter().copied()).collect();
            // Two files can have the same module above them.
            places.sort_unstable();
            places.dedup();
        }
        every(&name)
    }

    /// The meanings of `name`, and of an import of `head`, in the innermost block of `file` around `at` that has one.
    fn innermost(&self, file: usize, at: usize, name: &str, head: &str) -> Vec<Meaning<'a>> {
        let meanings = |name: &str| self.named[file].get(name).map(Vec::as_slice).unwrap_or_default();
        let items = meanings(name).iter().filter(|(_, meaning)| matches!(meaning, Meaning::Item(..)));
        let imports = meanings(head).iter().filter(|(_, meaning)| matches!(meaning, Meaning::Import(_)));
        let around: Vec<_> = items.chain(imports).filter(|((open, close), _)| *open <= at && at < *close).collect();
        let open = around.iter().map(|(block, _)| block.0).max();
        around.into_iter().filter(|(block, _)| Some(block.0) == open).map(|(_, meaning)| *meaning).collect()
    }

    /// Whether a value of the type `ty`, which `file` writes at `at`, has an app in its own memory.
    fn holds(&self, file: usize, at: usize, ty: &str, steps: usize) -> bool {
        let any =
            |list: &str| param_spans(list.as_bytes(), (0, list.len())).into_iter().any(|(from, to)| self.holds(file, at, &list[from..to], steps));
        if let Some(parts) = ty.strip_prefix('(').and_then(|ty| ty.strip_suffix(')')) {
            return any(parts);
        }
        if let Some(items) = ty.strip_prefix('[').and_then(|ty| ty.strip_suffix(']')) {
            return any(items.rsplit_once(';').map_or(items, |(item, _)| item));
        }
        let (path, arguments) = ty.strip_suffix('>').and_then(|ty| ty.split_once('<')).unwrap_or((ty, ""));
        let name = path.rsplit(':').next().unwrap_or_default();
        if !path.bytes().all(|c| is_ident(c) || c == b':') {
            return false;
        }
        name == APP || if IN_PLACE.contains(&name) && !arguments.is_empty() { any(arguments) } else { self.names_app(file, at, path, steps) }
    }
}

/// The files of the module above the file `path`. A module without a file of its own is passed by.
fn above(path: &str, by_path: &HashMap<&str, usize>) -> Vec<usize> {
    let mut module = path.to_owned();
    loop {
        let Some((_, mut parents)) = module_parent(&module) else { return vec![] };
        let found: Vec<usize> = parents.iter().filter_map(|parent| by_path.get(parent.as_str()).copied()).collect();
        let Some(next) = parents.pop().filter(|_| found.is_empty()) else { return found };
        module = next;
    }
}

/// Where the value of a field starts after its name, as in `app: app()`, or the start of `span` without one.
fn value_start(m: &[u8], (from, to): Span) -> usize {
    let (_, end) = name_at(m, from);
    let colon = skip_ws(m, end);
    if colon < to && m[colon] == b':' && m.get(colon + 1) != Some(&b':') { colon + 1 } else { from }
}

#[cfg(test)]
mod tests {
    use super::super::{finish, git, is_scanned, places};
    use super::*;

    const TESTS: &str = "crates/ui-egui/src/panels/tests.rs";
    const LIB: &str = "crates/ui-egui/src/lib.rs";
    const PANELS: &str = "crates/ui-egui/src/panels.rs";
    const FILL: &str = "crates/ui-egui/src/dialogs/fill.rs";
    const STROKE: &str = "crates/ui-egui/src/dialogs/stroke.rs";

    /// A test with a table of three calls of `made`.
    const LIST: &str = "fn t() {\n    check([made(), made(), made()]);\n}\n";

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

    /// The function `name`, which gives a value of the type `ty`.
    fn function(name: &str, ty: &str) -> String {
        format!("pub fn {name}() -> {ty} {{\n    make()\n}}\n")
    }

    /// How many tables there are in the file [`TESTS`] with the code `src` and in the files `others`.
    fn count(src: &str, others: &[(&str, &str)]) -> usize {
        found(&[&[(TESTS, src)][..], others].concat()).len()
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
        let assigned = "    let mut left = app();\n    let mut right = app();\n    let mut last = app();\n    [left, right, last] = more();\n";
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
            ("the pattern of a `let`", "    let app = app();\n    let [app, second, third] = ids;\n", "[second, third]"),
            ("the pattern of an assignment", assigned, "[left, right]"),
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
            "egui_kittest::Harness<'static, VectorcraftApp>",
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
    fn a_name_of_another_file_comes_from_an_include_or_a_module_above() {
        let (app, number) = (function("made", "VectorcraftApp"), function("made", "u8"));
        let (app, number) = (app.as_str(), number.as_str());
        let (shared, rows) = ("crates/ui-egui/src/shared.rs", "crates/ui-egui/src/tests/support/rows.rs");
        let (of_fill, tests_fill) = ("crates/ui-egui/src/panels/fill.rs", "crates/ui-egui/src/panels/tests_fill.rs");
        let above = "use super::*;\n";
        let below = format!("{above}{LIST}");
        let number_below = format!("{above}{number}");
        let with_path = format!("#[path = \"tests_fill.rs\"]\nmod tests;\n{app}");
        let with_raw_path = with_path.replace("\"tests_fill.rs\"", "r#\"tests_fill.rs\"#");
        let include = "include!(\"../shared.rs\");\n";
        // A test module takes the file with the table and has a function of its own, beside another one of that name.
        let in_module = |path: &str| format!("{number}mod held {{\n    include!({path});\n    {app}}}\n");
        let (of_checks, tests_of_checks) = ("crates/ui-egui/src/checks/tests_cases.rs", "crates/ui-egui/src/checks/tests.rs");
        let checks = |outside: &str, inside: &str, module: &str| format!("{outside}#[cfg(test)]\nmod checks {{\n    {inside}    {module}\n}}\n");
        let number_in_checks = checks(app, number, "#[path = r\"tests_cases.rs\"]\n    mod cases;");
        let app_in_checks = checks(number, app, "mod tests;");
        for (case, src, others, tables) in [
            ("no file declares it", below.clone(), vec![], 0),
            ("the module above gives an app", below.clone(), vec![(PANELS, app), (FILL, number)], 1),
            ("the module above gives a number", below.clone(), vec![(PANELS, number), (FILL, app)], 0),
            ("a module further up gives an app", below.clone(), vec![(PANELS, above), (LIB, app), (FILL, number)], 1),
            ("the module above counts before one further up", below.clone(), vec![(PANELS, number_below.as_str()), (LIB, app)], 0),
            ("the file gives an app", format!("{below}{app}"), vec![(PANELS, number)], 1),
            ("the file gives a number", format!("{below}{number}"), vec![(PANELS, app)], 0),
            ("an included file gives an app", format!("{below}{include}"), vec![(shared, app), (PANELS, number)], 1),
            ("an included file gives a number", format!("{below}{include}"), vec![(shared, number), (PANELS, app)], 0),
            ("an included file in a module", format!("{number}mod rows {{\n    {include}{LIST}}}\n"), vec![(shared, app)], 1),
            ("a table in an included file", format!("include!(\"../tests/support/rows.rs\");\n{app}"), vec![(rows, LIST), (LIB, number)], 1),
            ("an `include!` with a raw string", in_module("r\"../tests/support/rows.rs\""), vec![(rows, LIST)], 1),
            (
                "an `include!` of a path that starts at the package",
                in_module("concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/tests/support/rows.rs\")"),
                vec![(rows, LIST)],
                1,
            ),
            ("a `#[path]` in a module that gives a number", String::new(), vec![(of_checks, below.as_str()), (LIB, number_in_checks.as_str())], 0),
            ("a `mod` in a module that gives an app", String::new(), vec![(tests_of_checks, below.as_str()), (LIB, app_in_checks.as_str())], 1),
            ("a file that a `#[path]` loads", String::new(), vec![(tests_fill, below.as_str()), (of_fill, with_path.as_str()), (PANELS, number)], 1),
            (
                "a `#[path]` with a raw string",
                String::new(),
                vec![(tests_fill, below.as_str()), (of_fill, with_raw_path.as_str()), (PANELS, number)],
                1,
            ),
            ("files without a way to them agree", LIST.to_owned(), vec![(PANELS, app), (FILL, app)], 1),
            ("files without a way to them differ", LIST.to_owned(), vec![(PANELS, app), (FILL, number)], 0),
        ] {
            assert_eq!(count(&src, &others), tables, "{case}");
        }
    }

    #[test]
    fn an_import_or_a_path_counts_when_every_item_of_the_name_gives_an_app() {
        let (app, number) = (function("made", "VectorcraftApp"), function("made", "u8"));
        let (app, number) = (app.as_str(), number.as_str());
        let (other, row) = (function("app", "VectorcraftApp"), function("made", "Row"));
        let rows = (FILL, "pub struct Row {\n    app: VectorcraftApp,\n}\n");
        let paths = LIST.replace("made()", "super::made()");
        let import = format!("use super::*;\nuse crate::dialogs::fill::made;\n{LIST}");
        let window = function("made", "egui_kittest::Harness<'static, u8>");
        for (case, src, others, tables) in [
            ("a path to an app", paths.clone(), vec![(PANELS, app)], 1),
            ("a path to one of two functions", paths, vec![(PANELS, app), (FILL, number)], 0),
            ("an import of an app", import.clone(), vec![(PANELS, app), (FILL, app)], 1),
            ("an import beside the module above", import, vec![(PANELS, app), (FILL, number)], 0),
            (
                "an import with a new name",
                format!("use crate::dialogs::fill::app as made;\n{LIST}"),
                vec![(FILL, other.as_str()), (STROKE, number)],
                1,
            ),
            ("an import from another crate", format!("use egui_kittest::made;\n{LIST}"), vec![(FILL, app)], 0),
            ("a type", format!("use crate::dialogs::fill::Row;\n{row}{LIST}"), vec![rows], 1),
            ("a type that the file does not import", format!("{row}{LIST}"), vec![rows], 1),
            ("a type of another crate", format!("use vectorcraft_engine::Row;\n{row}{LIST}"), vec![rows], 0),
            ("a type of the file", format!("enum Row {{\n    Closed,\n}}\n{row}{LIST}"), vec![rows], 0),
            (
                "the arguments of a type",
                format!("{window}{LIST}"),
                vec![(FILL, "pub type Harness = egui_kittest::Harness<'static, VectorcraftApp>;\n")],
                0,
            ),
        ] {
            assert_eq!(count(&src, &others), tables, "{case}");
        }
        let list = LIST.replace("made()", "VectorcraftApp::new()");
        assert_eq!(count(&list, &[(LIB, "impl VectorcraftApp {\n    pub fn new() -> Self {\n        make()\n    }\n}\n")]), 1);
        assert_eq!(count(&list, &[(LIB, number)]), 0);
    }

    #[test]
    fn a_name_has_the_meaning_of_the_innermost_block() {
        let list = "check([made(), made(), made()]);";
        let (app, number) = ("fn made() -> VectorcraftApp { make() }", "fn made() -> u8 { make() }");
        let row = "fn made() -> Row { make() }";
        for (case, src, lines) in [
            ("a function in each test", format!("fn a() {{\n{app}\n{list}\n}}\nfn b() {{\n{number}\n{list}\n}}\n"), vec![3]),
            ("an app in the test", format!("{number}\nfn a() {{\n{list}\n{app}\n}}\nfn b() {{\n{list}\n}}\n"), vec![3]),
            ("a number in the test", format!("{app}\nfn a() {{\n{number}\n{list}\n}}\nfn b() {{\n{list}\n}}\n"), vec![7]),
            ("a function of another test", format!("fn a() {{\n{app}\n}}\nfn b() {{\n{list}\n}}\n"), vec![]),
            ("a block in the test", format!("fn a() {{\n{{\n{app}\n{list}\n}}\n{list}\n}}\n"), vec![4]),
            ("two modules", format!("mod a {{\n{app}\nfn t() {{\n{list}\n}}\n}}\nmod b {{\n{number}\nfn t() {{\n{list}\n}}\n}}\n"), vec![4]),
            (
                "a struct in the test",
                format!("struct Row {{ n: u8 }}\nfn a() {{\nstruct Row {{ app: VectorcraftApp }}\n{row}\n{list}\n}}\nfn b() {{\n{row}\n{list}\n}}\n"),
                vec![5],
            ),
            ("an import in the test", format!("{app}\nfn a() {{\nuse other::made;\n{list}\n}}\nfn b() {{\n{list}\n}}\n"), vec![7]),
        ] {
            assert_eq!(found(&[(TESTS, &src)]).iter().map(|hit| hit.line).collect::<Vec<_>>(), lines, "{case}");
        }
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
        let fixture = "crates/ui-egui/src/fixture.rs";
        let src = "fn app() -> VectorcraftApp { make() }\nfn fixture() {\n    check([app(), app(), app()]);\n}\n";
        assert_eq!(places(&found(&[(LIB, "#[cfg(test)]\nmod fixture;\n"), (fixture, src)])), [(fixture, 3)]);
        assert!(found(&[(LIB, "mod fixture;\n"), (fixture, src)]).is_empty());
        let helper = "crates/ui-egui/src/fixtures/helper.rs";
        for path in ["\"fixtures/helper.rs\"", "r\"fixtures/helper.rs\"", "r#\"fixtures/helper.rs\"#"] {
            let lib = format!("#[cfg(test)]\n#[path = {path}]\nmod fixture;\n");
            assert_eq!(places(&found(&[(LIB, &lib), (helper, src)])), [(helper, 3)], "{path}");
        }
    }

    #[test]
    fn a_table_in_a_file_that_only_test_code_includes_is_reported() {
        let (shared, more) = ("crates/ui-egui/src/shared.rs", "crates/ui-egui/src/more.rs");
        let src = "fn app() -> VectorcraftApp { make() }\nfn shared() {\n    check([app(), app(), app()]);\n}\n";
        let include = "include!(\"shared.rs\");\n";
        let in_tests = format!("#[cfg(test)]\nmod checks {{\n    {include}}}\n");
        let from_manifest = in_tests.replace("\"shared.rs\"", "concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/shared.rs\")");
        for (case, lib, others, reported) in [
            ("a test module", in_tests.clone(), vec![], true),
            ("a test", format!("#[test]\nfn t() {{\n    {include}}}\n"), vec![], true),
            ("an `include!` that only test builds have", format!("#[cfg(test)]\n{include}"), vec![], true),
            ("a path that starts at the package", from_manifest, vec![], true),
            ("code that ships", include.to_owned(), vec![], false),
            ("a module that ships", format!("mod checks {{\n    {include}}}\n"), vec![], false),
            ("a test module and code that ships", format!("{in_tests}{include}"), vec![], false),
            ("a test module, and a `mod` that ships", format!("{in_tests}mod shared;\n"), vec![], false),
            ("a test module, and a `mod` of test builds", format!("{in_tests}#[cfg(test)]\nmod shared;\n"), vec![], true),
            ("a file of tests", String::new(), vec![(TESTS, "include!(\"../shared.rs\");\n")], true),
            ("a file of tests and code that ships", include.to_owned(), vec![(TESTS, "include!(\"../shared.rs\");\n")], false),
            ("a file that test code includes", in_tests.replace("shared", "more"), vec![(more, include)], true),
            ("a file that code which ships includes", "include!(\"more.rs\");\n".to_owned(), vec![(more, include)], false),
            ("a module that only test builds load", "#[cfg(test)]\nmod more;\n".to_owned(), vec![(more, include)], true),
            (
                "a file that includes itself",
                in_tests.replace("shared", "more"),
                vec![(more, "include!(\"more.rs\");\ninclude!(\"shared.rs\");\n")],
                false,
            ),
        ] {
            let hits = found(&[&[(LIB, lib.as_str()), (shared, src)][..], &others[..]].concat());
            assert_eq!(places(&hits), if reported { vec![(shared, 3)] } else { vec![] }, "{case}");
        }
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
        // A list with one row on each line.
        let longer = "crates/ui-egui/src/rows/tests.rs";
        let rows = |count: usize| {
            format!("fn app() -> VectorcraftApp {{\n    make()\n}}\nfn t() {{\n    check([\n{}    ]);\n}}\n", "        app(),\n".repeat(count))
        };
        write(longer, &rows(4));
        // Two functions with a part of their own, of which the first has a table.
        let pair = "crates/ui-egui/src/pair/tests.rs";
        let (one, other) = (|own: &str| format!("fn a() {{\n    first();\n{own}}}\n"), |own: &str| format!("fn b() {{\n    second();\n{own}}}\n"));
        let of_pair = |first: &str, second: &str| format!("fn app() -> VectorcraftApp {{\n    make()\n}}\n{first}{second}");
        let list = "    check([app(), app(), app()]);\n";
        write(pair, &of_pair(&one(list), &other("")));
        // Two functions whose tables have three and four rows.
        let both = "crates/ui-egui/src/both/tests.rs";
        let long = |count: usize| format!("    check([\n{}    ]);\n", "        app(),\n".repeat(count));
        write(both, &of_pair(&one(&long(3)), &other(&long(4))));
        git(root, &["init", "--quiet"]).unwrap();
        git(root, &["add", "-A"]).unwrap();
        let base = git(root, &["write-tree"]).unwrap();
        let found = || {
            let files: Vec<String> = crate::repo_files(root).unwrap().into_iter().filter(|path| is_scanned(path)).collect();
            since(root, &base, &files).unwrap()
        };
        assert_eq!(places(&found()), [], "nothing changed");
        write(longer, &rows(5));
        assert_eq!(places(&found()), [(longer, 5)], "one more row");
        write(longer, &rows(3));
        assert_eq!(places(&found()), [], "a row less");
        write(longer, &rows(4));
        write(TESTS, &format!("// The tables of the panels.\n{old}"));
        assert_eq!(places(&found()), [], "the table of the base is on another line");
        let on_lines = "    {\n        check([\n            app(),\n            app(),\n            app(),\n        ]);\n    }\n";
        for (case, src, lines) in [
            ("the table moved to the other function", of_pair(&one(""), &other(list)), vec![]),
            ("the table moved and has other line breaks", of_pair(&one(""), &other(on_lines)), vec![]),
            ("the whole function moved", of_pair(&other(""), &one(list)), vec![]),
            ("the table moved and has one more row", of_pair(&one(""), &other(&list.replace("[app()", "[app(), app()"))), vec![9]),
            ("a copy in the other function", of_pair(&one(list), &other(list)), vec![10]),
        ] {
            write(pair, &src);
            assert_eq!(places(&found()), lines.into_iter().map(|line| (pair, line)).collect::<Vec<_>>(), "{case}");
        }
        // The first function is in another file now.
        let moved = "crates/ui-egui/src/moved/tests.rs";
        write(moved, &of_pair(&one(list), ""));
        for (case, src, lines) in [
            ("the function moved to another file", of_pair("", &other("")), vec![]),
            ("it moved, and the function that stayed has a copy", of_pair("", &other(list)), vec![6]),
            ("it moved, and a function on its old lines has a copy", of_pair(&one(list).replace("fn a()", "fn c()"), &other("")), vec![6]),
        ] {
            write(pair, &src);
            assert_eq!(places(&found()), lines.into_iter().map(|line| (pair, line)).collect::<Vec<_>>(), "{case}");
        }
        std::fs::remove_file(root.join(moved)).unwrap();
        write(pair, &of_pair(&one(list), &other("")));
        write(both, &of_pair(&one(&long(4)), &other(&long(3))));
        assert_eq!(places(&found()), [], "two tables changed places");
        write(both, &of_pair(&one(&long(4)), &other(&long(4))));
        assert_eq!(places(&found()), [(both, 6)], "one of them has one more row");
        write(both, &of_pair(&one(&long(3)), &other(&long(4))));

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
