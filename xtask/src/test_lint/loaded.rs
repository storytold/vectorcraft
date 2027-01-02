//! The `unloaded-file` rule: a source file that no package builds.
//!
//! A `.rs` file without a `mod` for it is no part of a crate. The compiler does not read it, so its code does
//! nothing and its tests do not run, and no build fails.
//!
//! The rule starts at the targets of each package: `src/lib.rs`, `src/main.rs`, the build script, the files of
//! `src/bin`, `tests`, `examples` and `benches`, and the paths that its `Cargo.toml` gives. From there it follows
//! every `mod name;`, also one inside an inline module, with a `#[path]` or a `cfg_attr` that gives a path, and
//! every `include!` of a path that is written out or starts at `CARGO_MANIFEST_DIR`. A `cfg` that leaves a module
//! out of some builds, or of all of them, does not count: its file is loaded.
//!
//! The rule does not see a module that a macro names (`mod $name;`) or a file that a test hands to a compiler. An
//! allow comment on the first line of such a file keeps it.
//! A `mod` inside a `macro_rules!` body counts as a load even if nothing calls the macro.
//!
//! The same walk finds the lints that the files above a file turn off for it ([`LintsOff`]). An `allow` in a
//! `cfg_attr` counts, as it does inside a file.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::plugin_time::uncommented;
use super::types::{DEAD_CODE, TYPE_COMPLEXITY, WARNINGS, turned_off, turned_on};
use super::{
    File, Hit, InlineRoute, ModuleIndex, Rule, allows, cfg_attr_paths, ident_char, inline_routes, is_allowed, join_path, mask, matching, name_at,
    parallel, path_attr, read_all, read_small, skip_ws, source_whitespace, unescape, words,
};

/// The lints that a rule reads an `allow` of.
const LINTS: [&[&str]; 2] = [DEAD_CODE, TYPE_COMPLEXITY];

/// The kinds of targets that Cargo finds by their place: the table of the kind in a manifest, the folder, and the
/// key that turns the search off.
const KINDS: [Kind; 4] = [("bin", "src/bin", "autobins"), TESTS, ("example", "examples", "autoexamples"), ("bench", "benches", "autobenches")];

/// The row of [`KINDS`] for the test programs.
const TESTS: Kind = ("test", "tests", "autotests");

type Kind = (&'static str, &'static str, &'static str);

type Lints = BTreeSet<&'static [&'static str]>;

/// The lints that are off where a file starts: a file above it has an `#[allow(…)]` on the `mod` or for all its code.
#[derive(Clone, Default)]
pub(super) struct LintsOff(HashMap<String, Lints>);

impl LintsOff {
    /// Whether a file above `path` turns the lint off and `m` leaves it off at `at`.
    pub(super) fn covers(&self, path: &str, m: &[u8], names: &'static [&'static str], at: usize) -> bool {
        self.0.get(path).is_some_and(|off| off.contains(names)) && !turned_on(m, names, at)
    }
}

/// The files that the targets of the packages build.
pub(super) struct Modules {
    /// The folders of the packages.
    packages: Vec<String>,
    /// The first file of each target. Some may not exist.
    roots: BTreeSet<String>,
    /// The files that other files load, each with those.
    loads: BTreeMap<String, Vec<Parent>>,
}

/// A file that loads another one, with the lints that it turns off and on where it does.
struct Parent {
    file: String,
    off: Lints,
    on: Lints,
}

/// A file to read as a part of a package.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Visit {
    file: String,
    /// Whether its `mod child;` loads the `child.rs` beside it: it is a `mod.rs` or the first file of a target, or a
    /// `#[path]` or an `include!` loads it.
    in_own_folder: bool,
    package: String,
}

/// A file that the code at `at` loads.
struct Load {
    file: String,
    in_own_folder: bool,
    at: usize,
}

impl Modules {
    /// The modules of the work tree. `repo` are all its files, and `files` the source files.
    pub(super) fn read(root: &Path, repo: &[String], files: &[String]) -> Result<Modules, String> {
        Ok(Modules::of(files, &manifests(root, repo)?, &|path| read_small(root, path)))
    }

    /// The modules of `files`, read through `read`. `manifests` are the paths and the texts of each `Cargo.toml`.
    fn of(files: &[String], manifests: &[(String, String)], read: &(dyn Fn(&str) -> Option<String> + Sync)) -> Modules {
        let known: HashSet<&str> = files.iter().map(String::as_str).collect();
        let mut modules = Modules { packages: vec![], roots: BTreeSet::new(), loads: BTreeMap::new() };
        let mut next: Vec<Visit> = vec![];
        for (path, manifest) in manifests {
            let package = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            let Some(roots) = roots(package, manifest, files) else { continue };
            next.extend(roots.iter().map(|file| Visit { file: file.clone(), in_own_folder: true, package: package.to_owned() }));
            modules.roots.extend(roots);
            modules.packages.push(package.to_owned());
        }
        let mut seen: HashSet<Visit> = HashSet::new();
        while !next.is_empty() {
            next.retain(|visit| known.contains(visit.file.as_str()) && seen.insert(visit.clone()));
            let found = parallel::map(&next, |visit| read(&visit.file).map_or_else(Vec::new, |src| loads(visit, &src)));
            let mut below = vec![];
            for (visit, loaded) in next.iter().zip(found) {
                for (load, parent) in loaded.into_iter().filter(|(load, _)| known.contains(load.file.as_str())) {
                    below.push(Visit { file: load.file.clone(), in_own_folder: load.in_own_folder, package: visit.package.clone() });
                    modules.loads.entry(load.file).or_default().push(parent);
                }
            }
            next = below;
        }
        modules
    }

    /// A hit for each of `files` that no target loads. A file outside every package has none.
    pub(super) fn unloaded(&self, files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Vec<Hit> {
        let is_built = |path: &str| self.roots.contains(path) || self.loads.contains_key(path);
        let is_in = |path: &str, package: &str| package.is_empty() || path.strip_prefix(package).is_some_and(|rest| rest.starts_with('/'));
        let hit = |path: &String| {
            let src = read(path).unwrap_or_default();
            let file = File::new(path, &src);
            let hit = file.hit(0, Rule::UnloadedFile, "", "no `mod` or target loads the file, so nothing builds it".to_owned());
            (!is_allowed(&allows(&src, &file.m), hit.rule, hit.first, hit.line)).then_some(hit)
        };
        files.iter().filter(|path| !is_built(path) && self.packages.iter().any(|package| is_in(path, package))).filter_map(hit).collect()
    }

    /// The lints that every way to a file turns off.
    pub(super) fn lints_off(&self) -> LintsOff {
        let mut off: HashMap<&str, Lints> =
            self.loads.keys().filter(|file| !self.roots.contains(*file)).map(|file| (file.as_str(), Lints::from(LINTS))).collect();
        // Each pass takes away the lints that are on along one more step from a target.
        loop {
            let mut is_done = true;
            for (file, parents) in &self.loads {
                let Some(now) = off.get(file.as_str()) else { continue };
                let is_off = |parent: &Parent, lint: &'static [&'static str]| {
                    let above = off.get(parent.file.as_str()).is_some_and(|above| above.contains(lint));
                    parent.off.contains(lint) || (above && !parent.on.contains(lint))
                };
                let kept: Lints = now.iter().copied().filter(|lint| parents.iter().all(|parent| is_off(parent, lint))).collect();
                if kept.len() < now.len() {
                    off.insert(file, kept);
                    is_done = false;
                }
            }
            if is_done {
                break;
            }
        }
        LintsOff(off.into_iter().filter(|(_, off)| !off.is_empty()).map(|(file, off)| (file.to_owned(), off)).collect())
    }
}

/// The path and the text of each `Cargo.toml` of `repo`, the files of the work tree.
pub(super) fn manifests(root: &Path, repo: &[String]) -> Result<Vec<(String, String)>, String> {
    let paths: Vec<String> = repo.iter().filter(|path| path.rsplit('/').next() == Some("Cargo.toml")).cloned().collect();
    read_all(root, &paths)
}

/// A table of a manifest, such as `[package]` or one `[[bin]]`, with its `key = value` lines.
struct Table<'a> {
    name: &'a str,
    values: Vec<(&'a str, &'a str)>,
}

fn tables(manifest: &str) -> Vec<Table<'_>> {
    let mut found: Vec<Table> = vec![];
    for line in manifest.lines() {
        let line = uncommented(line).trim();
        if line.starts_with('[') && line.ends_with(']') {
            found.push(Table { name: line.trim_matches(['[', ']']).trim(), values: vec![] });
        } else if let (Some(table), Some((key, value))) = (found.last_mut(), line.split_once('=')) {
            table.values.push((key.trim(), value.trim()));
        }
    }
    found
}

impl<'a> Table<'a> {
    fn get(&self, key: &str) -> Option<&'a str> {
        self.values.iter().find(|(own, _)| *own == key).map(|&(_, value)| value)
    }
}

/// The texts in quotes in the value of a manifest.
fn quoted(value: &str) -> Vec<&str> {
    value.split(['"', '\'']).skip(1).step_by(2).collect()
}

/// The first files of the targets that the package in the folder `package` can have. `None` for a manifest without a
/// package.
fn roots(package: &str, manifest: &str, files: &[String]) -> Option<BTreeSet<String>> {
    let tables = tables(manifest);
    let about = tables.iter().find(|table| table.name == "package")?;
    let in_package = |file: &str| join_path(package, file);
    let mut found: BTreeSet<String> = about.get("build").map_or_else(|| vec!["build.rs"], quoted).into_iter().map(in_package).collect();
    match tables.iter().find(|table| table.name == "lib") {
        Some(lib) => found.extend(lib.get("path").map_or_else(|| vec!["src/lib.rs"], quoted).into_iter().map(in_package)),
        None if about.get("autolib") != Some("false") => found.extend([in_package("src/lib.rs")]),
        None => {}
    }
    let name = about.get("name").map(quoted).and_then(|names| names.first().copied()).unwrap_or_default();
    if is_default(&tables, about, "bin", "autobins", name) {
        found.insert(in_package("src/main.rs"));
    }
    for kind in KINDS {
        found.extend(targets(package, &tables, about, kind, files));
    }
    Some(found)
}

/// The first files of the test programs that the package in the folder `package` has.
pub(super) fn test_programs(package: &str, manifest: &str, files: &[String]) -> BTreeSet<String> {
    let tables = tables(manifest);
    let about = tables.iter().find(|table| table.name == "package");
    about.map(|about| targets(package, &tables, about, TESTS, files)).unwrap_or_default()
}

/// The first files of the targets of one kind: those at a path that the manifest gives, and those in the folder of
/// the kind.
fn targets(package: &str, tables: &[Table<'_>], about: &Table<'_>, (kind, folder, auto): Kind, files: &[String]) -> BTreeSet<String> {
    let given = tables.iter().filter(|table| table.name == kind).filter_map(|table| table.get("path")).flat_map(quoted);
    let folder = format!("{}/", join_path(package, folder));
    let is_root = |file: &str| file.strip_prefix(&folder).and_then(target_name).is_some_and(|name| is_default(tables, about, kind, auto, name));
    given.map(|file| join_path(package, file)).chain(files.iter().filter(|file| is_root(file)).cloned()).collect()
}

/// Whether the target `name` of a kind is at the default place for its name. A target that the manifest does not list
/// is there when Cargo searches for the kind.
fn is_default(tables: &[Table<'_>], about: &Table<'_>, kind: &str, auto: &str, name: &str) -> bool {
    let listed = tables.iter().find(|table| table.name == kind && table.get("name").is_some_and(|own| quoted(own) == [name]));
    listed.map_or(about.get(auto) != Some("false"), |table| table.get("path").is_none())
}

/// The name of the target that `file`, a path in a folder such as `tests`, is the first file of.
fn target_name(file: &str) -> Option<&str> {
    match file.split_once('/') {
        None => file.strip_suffix(".rs"),
        Some((name, "main.rs")) => Some(name),
        Some(_) => None,
    }
}

/// The files that the file of `visit` with the text `src` loads. Some may not exist.
fn loads(visit: &Visit, src: &str) -> Vec<(Load, Parent)> {
    if !may_load(src) {
        return vec![];
    }
    let m = mask(src);
    let named: Vec<_> = LINTS.into_iter().filter(|names| names.iter().chain(WARNINGS).any(|name| src.contains(*name))).collect();
    let with_parent = |load: Load| {
        let off = named.iter().copied().filter(|lint| turned_off(&m, lint, load.at)).collect();
        let on = named.iter().copied().filter(|lint| turned_on(&m, lint, load.at)).collect();
        (load, Parent { file: visit.file.clone(), off, on })
    };
    declared(visit, src, &m).into_iter().chain(included(visit, src, &m)).map(with_parent).collect()
}

/// Whether `src` can have a `mod name;` or an `include!`. Most files have neither.
fn may_load(src: &str) -> bool {
    let declares = |(at, word): (usize, &str)| {
        let name = src[at + word.len()..].trim_start_matches(source_whitespace);
        let after = name.strip_prefix("r#").unwrap_or(name).trim_start_matches(ident_char).trim_start_matches(source_whitespace);
        // A comment can come before or after the name.
        after.starts_with([';', '/'])
    };
    // `include !` with a space or a comment before the `!` is the same.
    let includes = |(at, word): (usize, &str)| src[at + word.len()..].trim_start_matches(source_whitespace).starts_with(['!', '/']);
    src.match_indices("include").any(includes) || src.match_indices("mod").any(declares)
}

/// The files that the `mod name;` declarations load.
fn declared(visit: &Visit, src: &str, m: &[u8]) -> Vec<Load> {
    let (dir, file) = visit.file.rsplit_once('/').unwrap_or(("", &visit.file));
    let inline = ModuleIndex::new(m);
    let src = src.as_bytes();
    let mut found = vec![];
    for at in words(m, b"mod", 0, m.len()) {
        let mut start = skip_ws(m, at + "mod".len());
        if m[start..].starts_with(b"r#") {
            start += "r#".len();
        }
        let (start, end) = name_at(m, start);
        if end == start || m.get(skip_ws(m, end)) != Some(&b';') {
            continue;
        }
        let name = String::from_utf8_lossy(&m[start..end]);
        let item = m[..at].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |end| end + 1);
        let plain = path_attr(m, src, item, at);
        let is_plain = plain.is_none();
        let paths: Vec<String> = plain.into_iter().chain(cfg_attr_paths(m, src, item, at).into_iter().map(|(_, path)| path)).collect();
        // Reading the inline modules around a declaration goes through the whole text before it.
        let routes = if inline.at(at).is_some() { inline_routes(m, src, at) } else { vec![InlineRoute::default()] };
        for route in &routes {
            let folder = route.path_dir(dir, file, visit.in_own_folder);
            found.extend(paths.iter().map(|path| Load { file: join_path(&folder, path), in_own_folder: true, at }));
            if is_plain {
                let beside = route.name_dir(dir, file, visit.in_own_folder);
                found.push(Load { file: join_path(&beside, &format!("{name}.rs")), in_own_folder: false, at });
                found.push(Load { file: join_path(&beside, &format!("{name}/mod.rs")), in_own_folder: true, at });
            }
        }
    }
    found
}

/// The files that the `include!`s load.
fn included(visit: &Visit, src: &str, m: &[u8]) -> Vec<Load> {
    let dir = visit.file.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut found = vec![];
    for at in words(m, b"include", 0, m.len()) {
        let bang = skip_ws(m, at + "include".len());
        if m.get(bang) != Some(&b'!') {
            continue;
        }
        let open = skip_ws(m, bang + 1);
        let Some(close) = matching(m, open) else { continue };
        let texts = texts(src, m, open, close);
        // `concat!(env!("CARGO_MANIFEST_DIR"), "/src/shared.rs")`
        let (base, rest) = match texts.split_first() {
            Some((first, rest)) if first == "CARGO_MANIFEST_DIR" => (visit.package.as_str(), rest),
            _ => (dir, texts.as_slice()),
        };
        found.push(Load { file: join_path(base, &rest.concat()), in_own_folder: true, at });
    }
    found
}

/// The values of the string literals between `from` and `to`.
fn texts(src: &str, m: &[u8], from: usize, to: usize) -> Vec<String> {
    // The mask keeps the quotes and nothing between them.
    let quotes: Vec<usize> = (from..to).filter(|&at| m[at] == b'"').collect();
    let text = |pair: &[usize; 2]| {
        let [start, end] = *pair;
        let is_raw = m[..start].iter().rev().find(|&&c| c != b'#') == Some(&b'r');
        let body = &src[start + 1..end];
        if is_raw { body.to_owned() } else { unescape(body) }
    };
    quotes.as_chunks::<2>().0.iter().map(text).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::*;

    const MANIFEST: &str = "crates/x/Cargo.toml";
    const PACKAGE: &str = "[package]\nname = \"x\"\n";

    /// The modules of a package in `crates/x` with the manifest `manifest` and the files `files`.
    fn modules(manifest: &str, files: &[(&str, &str)]) -> (Modules, Vec<String>) {
        let paths: Vec<String> = files.iter().map(|(path, _)| (*path).to_owned()).collect();
        let read = |path: &str| files.iter().find(|(own, _)| *own == path).map(|(_, src)| (*src).to_owned());
        (Modules::of(&paths, &[(MANIFEST.to_owned(), manifest.to_owned())], &read), paths)
    }

    /// The files of `files` that nothing loads.
    fn unloaded(manifest: &str, files: &[(&str, &str)]) -> Vec<String> {
        let (modules, paths) = modules(manifest, files);
        let read = |path: &str| files.iter().find(|(own, _)| *own == path).map(|(_, src)| (*src).to_owned());
        modules.unloaded(&paths, &read).into_iter().map(|hit| hit.path).collect()
    }

    #[test]
    fn a_file_that_no_module_loads_is_reported() {
        let lib = "// mod gone;\nmod a;\nconst TEXT: &str = \"mod gone;\";\nmod gone_too {}\n";
        let files = [
            ("crates/x/src/lib.rs", lib),
            ("crates/x/src/a.rs", "mod b;\n"),
            ("crates/x/src/a/b.rs", ""),
            ("crates/x/src/b.rs", ""),
            ("crates/x/src/gone.rs", "mod child;\n"),
            ("crates/x/src/gone/child.rs", ""),
            ("crates/x/src/gone_too.rs", ""),
            ("crates/y/src/lib.rs", ""),
        ];
        assert_eq!(
            unloaded(PACKAGE, &files),
            ["crates/x/src/b.rs", "crates/x/src/gone.rs", "crates/x/src/gone/child.rs", "crates/x/src/gone_too.rs"],
            "`crates/y` has no manifest"
        );
        assert_eq!(unloaded("[workspace]\nmembers = [\"src\"]\n", &files), Vec::<String>::new());
    }

    #[test]
    fn each_way_to_load_a_module_is_followed() {
        let lib = "crates/x/src/lib.rs";
        for (declaration, file) in [
            ("mod a;", "crates/x/src/a.rs"),
            ("pub(crate) mod a;", "crates/x/src/a/mod.rs"),
            ("mod r#type;", "crates/x/src/type.rs"),
            ("mod r#type { mod child; }", "crates/x/src/type/child.rs"),
            ("#[cfg(windows)]\nmod a;", "crates/x/src/a.rs"),
            ("#[cfg(any())]\nmod a;", "crates/x/src/a.rs"),
            ("cfg_if! {\n    if #[cfg(unix)] {\n        mod a;\n    }\n}", "crates/x/src/a.rs"),
            ("mod a {\n    mod b;\n}", "crates/x/src/a/b.rs"),
            ("mod a {\n    mod c {\n        mod b;\n    }\n}", "crates/x/src/a/c/b.rs"),
            ("mod ma\u{df}e;", "crates/x/src/ma\u{df}e.rs"),
            ("mod ma\u{df}e {\n    mod b;\n}", "crates/x/src/ma\u{df}e/b.rs"),
            ("#[path = \"c\"]\nmod a {\n    mod b;\n}", "crates/x/src/c/b.rs"),
            ("#[path = \"../shared\"]\nmod a {\n    mod b;\n}", "crates/x/shared/b.rs"),
            ("#[path = \"../../x/other/b.rs\"]\nmod a;", "crates/x/other/b.rs"),
            ("#[cfg_attr(windows, path = \"w.rs\")]\nmod a;", "crates/x/src/w.rs"),
            ("#[cfg_attr(windows, path = \"w.rs\")]\nmod a;", "crates/x/src/a.rs"),
            ("include!(\"shared/a.rs\");", "crates/x/src/shared/a.rs"),
            ("include !(r\"shared/a.rs\");", "crates/x/src/shared/a.rs"),
            ("mod a /* the parts */;", "crates/x/src/a.rs"),
            ("mod /* the parts */ a;", "crates/x/src/a.rs"),
            ("mod\u{200e}/* the parts */ a;", "crates/x/src/a.rs"),
            ("macro_rules! unused { () => { mod a; }; }", "crates/x/src/a.rs"),
            ("include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/shared/a.rs\"));", "crates/x/shared/a.rs"),
        ] {
            assert_eq!(unloaded(PACKAGE, &[(lib, declaration), (file, "")]), Vec::<String>::new(), "{declaration} {file}");
            assert_eq!(unloaded(PACKAGE, &[(lib, ""), (file, "")]), [file], "{file}");
        }
        // `#[path]` takes the place of the default, and `include!` of a made file loads none of the tree.
        assert_eq!(unloaded(PACKAGE, &[(lib, "#[path = \"b.rs\"]\nmod a;"), ("crates/x/src/a.rs", "")]), ["crates/x/src/a.rs"]);
        let made = "include!(concat!(env!(\"OUT_DIR\"), \"/a.rs\"));";
        assert_eq!(unloaded(PACKAGE, &[(lib, made), ("crates/x/src/a.rs", "")]), ["crates/x/src/a.rs"]);
    }

    #[test]
    fn a_path_on_the_outermost_inline_module_starts_beside_the_file() {
        for (declaration, loaded) in [
            ("mod a { mod b; }", "crates/x/src/foo/a/b.rs"),
            ("mod a { #[path = \"b.rs\"] mod d; }", "crates/x/src/foo/a/b.rs"),
            ("#[path = \"c\"] mod a { mod b; }", "crates/x/src/c/b.rs"),
            ("#[path = \"c\"] mod a { #[path = \"b.rs\"] mod d; }", "crates/x/src/c/b.rs"),
            ("#[path = \"c\"] mod a { mod e { mod b; } }", "crates/x/src/c/e/b.rs"),
            ("#[path = \".\"] mod a { mod b; }", "crates/x/src/b.rs"),
            ("mod a { #[path = \"c\"] mod e { mod b; } }", "crates/x/src/foo/a/c/b.rs"),
            ("mod a { #[path = \"..\"] mod e { #[path = \"b.rs\"] mod d; } }", "crates/x/src/foo/b.rs"),
        ] {
            let all = [
                "crates/x/src/b.rs",
                "crates/x/src/c/b.rs",
                "crates/x/src/c/e/b.rs",
                "crates/x/src/foo/a/b.rs",
                "crates/x/src/foo/a/c/b.rs",
                "crates/x/src/foo/b.rs",
                "crates/x/src/foo/c/b.rs",
            ];
            let mut files = vec![("crates/x/src/lib.rs", "mod foo;\n"), ("crates/x/src/foo.rs", declaration)];
            files.extend(all.map(|path| (path, "")));
            assert_eq!(unloaded(PACKAGE, &files), all.into_iter().filter(|path| *path != loaded).collect::<Vec<_>>(), "{declaration}");
        }
        // The directory where the condition holds is beside the file, and the other one is in the folder of the file.
        let files = [
            ("crates/x/src/lib.rs", "mod foo;\n"),
            ("crates/x/src/foo.rs", "#[cfg_attr(windows, path = \"c\")]\nmod a {\n    mod b;\n}\n"),
            ("crates/x/src/a/b.rs", ""),
            ("crates/x/src/c/b.rs", ""),
            ("crates/x/src/foo/a/b.rs", ""),
            ("crates/x/src/foo/c/b.rs", ""),
        ];
        assert_eq!(unloaded(PACKAGE, &files), ["crates/x/src/a/b.rs", "crates/x/src/foo/c/b.rs"]);
    }

    #[test]
    fn a_module_loaded_by_its_path_looks_for_its_own_beside_it() {
        let lib = ("crates/x/src/lib.rs", "#[path = \"parts/shape.rs\"]\nmod a;\ninclude!(\"parts/text.rs\");\n");
        let files = [
            lib,
            ("crates/x/src/parts/shape.rs", "mod edge;\n"),
            ("crates/x/src/parts/edge.rs", ""),
            ("crates/x/src/parts/shape/edge.rs", ""),
            ("crates/x/src/parts/text.rs", "mod line;\n"),
            ("crates/x/src/parts/line.rs", ""),
        ];
        assert_eq!(unloaded(PACKAGE, &files), ["crates/x/src/parts/shape/edge.rs"]);
    }

    #[test]
    fn the_targets_of_a_package_are_loaded() {
        let files = [
            ("crates/x/build.rs", ""),
            ("crates/x/make.rs", ""),
            ("crates/x/src/main.rs", ""),
            ("crates/x/src/bin/one.rs", ""),
            ("crates/x/src/bin/two/main.rs", "mod part;\n"),
            ("crates/x/src/bin/two/part.rs", ""),
            ("crates/x/src/bin/two/other.rs", ""),
            ("crates/x/tests/it.rs", "mod common;\n"),
            ("crates/x/tests/common/mod.rs", ""),
            ("crates/x/tests/parts/main.rs", ""),
            ("crates/x/examples/show.rs", ""),
            ("crates/x/benches/speed.rs", ""),
            ("crates/x/fuzz/read.rs", ""),
        ];
        assert_eq!(unloaded(PACKAGE, &files), ["crates/x/make.rs", "crates/x/src/bin/two/other.rs", "crates/x/fuzz/read.rs"]);
        // The manifest names its build script and a test, and turns the search for tests off.
        let listed = "[package]\nbuild = \"make.rs\" # makes a table\nautotests = false\n\n[[test]]\nname = \"parts\"\n\n[[bin]]\nname = \"read\"\npath = \"fuzz/read.rs\"\n";
        assert_eq!(
            unloaded(listed, &files),
            ["crates/x/build.rs", "crates/x/src/bin/two/other.rs", "crates/x/tests/it.rs", "crates/x/tests/common/mod.rs"]
        );
        let programs = [("crates/x/src/main.rs", ""), ("crates/x/src/bin/one.rs", ""), ("crates/x/src/bin/two.rs", "")];
        let named = |name: &str| unloaded(&format!("{PACKAGE}autobins = false\n[[bin]]\nname = \"{name}\"\n"), &programs);
        assert_eq!(named("x"), ["crates/x/src/bin/one.rs", "crates/x/src/bin/two.rs"]);
        assert_eq!(named("one"), ["crates/x/src/main.rs", "crates/x/src/bin/two.rs"]);
        let elsewhere = format!("{PACKAGE}autolib = false\n[[bin]]\npath = \"src/entry.rs\"\nname = \"x\"\n[[bin]]\nname = \"y\"\n");
        let files = [("crates/x/src/entry.rs", ""), ("crates/x/src/lib.rs", ""), ("crates/x/src/main.rs", "")];
        assert_eq!(unloaded(&elsewhere, &files), ["crates/x/src/lib.rs", "crates/x/src/main.rs"]);
        let lib = format!("{PACKAGE}autolib = false\n[lib]# library\npath = 'src/lib # alternate.rs'# path\n");
        assert!(unloaded(&lib, &[("crates/x/src/lib # alternate.rs", "")]).is_empty());
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let read = |_: &str| Some("fn a() {}\n".to_owned());
        let (modules, paths) = modules(PACKAGE, &[("crates/x/src/a.rs", "")]);
        let failed = finish(&modules.unloaded(&paths, &read), 0, 1, "main").unwrap_err();
        assert!(failed.contains("crates/x/src/a.rs:1: [unloaded-file]"), "{failed}");
        let read = |_: &str| Some("// test-lint: allow unloaded-file a test compiles it\nfn a() {}\n".to_owned());
        assert_eq!(modules.unloaded(&paths, &read), []);
    }

    #[test]
    fn a_lint_is_off_when_every_way_to_the_file_turns_it_off() {
        let off = |lib: &str, main: &str| {
            let files = [
                ("crates/x/src/lib.rs", lib),
                ("crates/x/src/main.rs", main),
                ("crates/x/src/a.rs", "mod b;\n"),
                ("crates/x/src/a/b.rs", ""),
                ("crates/x/src/c.rs", ""),
            ];
            let off = modules(PACKAGE, &files).0.lints_off();
            ["crates/x/src/lib.rs", "crates/x/src/a.rs", "crates/x/src/a/b.rs", "crates/x/src/c.rs"]
                .map(|path| off.covers(path, b"fn d() {}", DEAD_CODE, 0))
        };
        assert_eq!(off("#[allow(dead_code)]\nmod a;\nmod c;\n", ""), [false, true, true, false]);
        assert_eq!(off("#![allow(dead_code)]\nmod a;\nmod c;\n", ""), [false, true, true, true]);
        assert_eq!(off("#[allow(dead_code)]\nmod a;\nmod c;\n", "mod a;\n"), [false, false, false, false]);
        assert_eq!(off("#[allow(clippy::type_complexity)]\nmod a;\n", ""), [false; 4]);
        assert_eq!(off("#[allow(warnings)]\nmod a;\nmod c;\n", ""), [false, true, true, false]);
        // A file in between turns it on again.
        let files = [
            ("crates/x/src/lib.rs", "#![allow(unused)]\nmod a;\n"),
            ("crates/x/src/a.rs", "#[deny(dead_code)]\nmod b;\nmod c;\n"),
            ("crates/x/src/a/b.rs", ""),
            ("crates/x/src/a/c.rs", ""),
        ];
        let off = modules(PACKAGE, &files).0.lints_off();
        let covers = |path: &str| off.covers(path, b"", DEAD_CODE, 0);
        assert_eq!([covers("crates/x/src/a/b.rs"), covers("crates/x/src/a/c.rs")], [false, true]);
        let src = b"#[deny(dead_code)]\nfn d() {}";
        assert!(!off.covers("crates/x/src/a/c.rs", src, DEAD_CODE, src.len() - 1));
        // An `allow(warnings)` leaves a lint with a `deny` of its own on.
        let files = [
            ("crates/x/src/lib.rs", "#![allow(warnings)]\n#[deny(dead_code)]\nmod a;\nmod c;\n"),
            ("crates/x/src/a.rs", ""),
            ("crates/x/src/c.rs", ""),
        ];
        let off = modules(PACKAGE, &files).0.lints_off();
        assert_eq!(["crates/x/src/a.rs", "crates/x/src/c.rs"].map(|path| off.covers(path, b"", DEAD_CODE, 0)), [false, true]);
    }

    #[test]
    fn a_complex_type_below_an_allow_is_not_reported() {
        let of_type = "fn read() -> Option<(Vec<(Vec<PathSeg>, Vec<f64>)>, f64, f64)> {\n    None\n}\n";
        let hits = |lib: &str, src: &str| {
            let files = [("crates/x/src/lib.rs", lib), ("crates/x/src/a.rs", src)];
            let ctx = Ctx { lints_off: modules(PACKAGE, &files).0.lints_off(), ..Ctx::default() };
            lint_file("crates/x/src/a.rs", src, &ctx).into_iter().map(|hit| hit.rule.id()).collect::<Vec<_>>()
        };
        let allow = "#[allow(clippy::type_complexity)]\nmod a;\n";
        assert_eq!(hits("mod a;\n", of_type), ["complex-type"]);
        assert_eq!(hits("#![allow(unused)]\nmod a;\n", of_type), ["complex-type"]);
        assert_eq!(hits(allow, of_type), Vec::<&str>::new());
        assert_eq!(hits(allow, &format!("#![deny(clippy::type_complexity)]\n{of_type}")), ["complex-type"]);
    }

    #[test]
    fn the_files_of_a_folder_are_read() {
        let root = tempfile::Builder::new().prefix("test-lint-loaded-").tempdir().unwrap();
        let files = [(MANIFEST, PACKAGE), ("crates/x/src/lib.rs", "mod a;\n"), ("crates/x/src/a.rs", ""), ("crates/x/src/b.rs", "")];
        for (path, src) in files {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, src).unwrap();
        }
        let repo = files.map(|(path, _)| path.to_owned());
        let modules = Modules::read(root.path(), &repo, &repo[1..]).unwrap();
        let hits = modules.unloaded(&repo[1..], &|path| read_small(root.path(), path));
        assert_eq!(hits.iter().map(|hit| hit.path.as_str()).collect::<Vec<_>>(), ["crates/x/src/b.rs"]);
    }
}
