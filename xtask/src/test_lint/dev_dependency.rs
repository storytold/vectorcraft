//! The `dev-dependency` rule: code that ships uses a crate that only the tests of its package have.
//!
//! A crate in `[dev-dependencies]` alone is there when the tests build, so `cargo test` accepts
//! `use vectorcraft_color::Color;` anywhere in the package. The build without the tests does not find it.
//!
//! The rule reads the packages in `crates` and `apps` that have a changed source file or a changed
//! `Cargo.toml`, with all of their code. It reports the first `use`, `extern crate` or path (`name::item`) of
//! such a crate in each file, outside the tests and what a `cfg` keeps to test builds.
//!
//! These are not reported:
//!
//! - A crate that a `[dependencies]` table for some target has too, also as an optional one.
//! - The package itself, which its programs use by its name and its tests can list with more features.
//! - A path without a `::` in front, when a `use` or a `mod` in its module gives its first name to something
//!   else, as `use eframe::wgpu;` does. An `extern crate eframe as wgpu;` in the root of a library or a program
//!   does that for all of its modules, and also for `::wgpu`. In a block with a `*` import from the package, a
//!   name that any of its files gives to something else.
//! - The code of a build script, an example and a fuzz target, and of a package in the folder of another one.
//! - A file outside `src`, as `build/tables.rs`, that uses a crate of `[build-dependencies]`.
//!
//! The rule goes by the name that the manifest has for a dependency. It misses a crate whose library has
//! another name than its package. It does not follow a `*` import to its module, so a file that uses the name
//! of the crate is left out when another module of the package binds the name.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::flow::Span;
use super::loops::shipped;
use super::plugin_time::entries;
use super::{
    File, Hit, Rule, allows, cached_read, changed_files, crate_of, discover_path_overrides, enclosing_block, git, is_allowed, is_ident, is_test_file,
    matching, module_cfgs, name_at, norm_words, parallel, read_all, read_small, skip_ws, statement_end, use_leaves, with_root_routes, words,
};

/// The `cfg` predicates that the module of each file inherits.
type Cfgs = HashMap<String, Vec<String>>;

/// For each package, the names in code of the crates that only its tests have.
type Names = BTreeMap<String, BTreeSet<String>>;

/// The hits in the packages that the change since `base` has a file of. `files` are the scanned files of the
/// work tree.
pub(super) fn since(root: &Path, base: &str, files: &[String]) -> Result<Vec<Hit>, String> {
    let manifests = git(root, &["diff", "--name-only", "-z", "--no-renames", base, "--", ":(glob)crates/*/Cargo.toml", ":(glob)apps/*/Cargo.toml"])?;
    let mut packages: BTreeSet<String> = changed_files(root, base)?.iter().map(|path| crate_of(path)).collect();
    packages.extend(manifests.split('\0').filter(|path| !path.is_empty()).map(crate_of));
    let read = cached_read(|path| read_small(root, path));
    let names = names(packages, &read);
    let own: Vec<String> = files.iter().filter(|path| names.contains_key(&crate_of(path)) && !is_test_file(path)).cloned().collect();
    let mut sources = read_all(root, &own)?;
    sources.retain(|(path, src)| has_a_name(&names, path, src) || is_named_root(&names, path));
    let paths: Vec<String> = sources.iter().map(|(path, _)| path.clone()).collect();
    let cfgs = module_cfgs(&paths, &read, &with_root_routes(discover_path_overrides(root, None, &read)?, files));
    Ok(hits(&sources, &names, &cfgs, &read))
}

/// The hits in all of `sources`. `read` gives the text of a manifest.
pub(super) fn all(sources: &[(String, String)], cfgs: &Cfgs, read: &dyn Fn(&str) -> Option<String>) -> Vec<Hit> {
    hits(sources, &names(sources.iter().map(|(path, _)| crate_of(path)).collect(), read), cfgs, read)
}

/// The names of each of `packages` that has any.
fn names(packages: BTreeSet<String>, read: &dyn Fn(&str) -> Option<String>) -> Names {
    let of = |package: String| {
        let names = dev_only(&read(&format!("{package}/Cargo.toml"))?);
        (!names.is_empty()).then_some((package, names))
    };
    packages.into_iter().filter_map(of).collect()
}

/// The names in code of the crates that `manifest` lists for the tests and not for the code that ships.
fn dev_only(manifest: &str) -> BTreeSet<String> {
    let (mut of_tests, mut others) = (BTreeSet::new(), BTreeSet::new());
    for (key, value) in entries(manifest) {
        if key == "package.name" || key == "lib.name" {
            others.insert(in_code(&value));
        }
        let Some((kind, name)) = dependency(&key) else { continue };
        if kind.ends_with("dev-") {
            of_tests.insert(name);
        } else if !kind.ends_with("build-") {
            others.insert(name);
        }
    }
    of_tests.difference(&others).cloned().collect()
}

/// The name in code of a crate or a package.
fn in_code(name: &str) -> String {
    name.trim_matches(['"', '\'']).replace('-', "_")
}

/// The crate that the manifest entry `key` is about, by its name in code, after what is in front of
/// `dependencies` there: `dev-dependencies.NAME`, `target.'cfg(unix)'.dependencies.NAME.features`.
fn dependency(key: &str) -> Option<(&str, String)> {
    let (kind, dependency) = key.rsplit_once("dependencies.")?;
    Some((kind, in_code(dependency.split('.').next().unwrap_or(dependency))))
}

/// Whether `file` is outside `src` and the build script of its package has the crate `name`. Such a file is a
/// module of the build script, which the tests can have too.
fn is_for_build_script(file: &Code, name: &str, read: &dyn Fn(&str) -> Option<String>) -> bool {
    let has_it = |manifest: String| {
        let entries = entries(&manifest);
        entries.iter().filter_map(|(key, _)| dependency(key)).any(|(kind, of)| kind.ends_with("build-") && of == name)
    };
    in_src(&file.package, file.path).is_none() && read(&format!("{}/Cargo.toml", file.package)).is_some_and(has_it)
}

/// Whether the text of a file has one of the names of its package.
fn has_a_name(names: &Names, path: &str, src: &str) -> bool {
    names.get(&crate_of(path)).is_some_and(|names| names.iter().any(|name| src.contains(name.as_str())))
}

/// Whether the file is the root of a library or a program of a package with names.
fn is_named_root(names: &Names, path: &str) -> bool {
    let package = crate_of(path);
    names.contains_key(&package) && in_src(&package, path).is_some_and(is_root)
}

/// Whether a folder between the package and the file has a manifest of its own, as `crates/plugins/example` does.
fn is_of_inner_package(path: &str, read: &dyn Fn(&str) -> Option<String>) -> bool {
    let package = crate_of(path).len();
    path.match_indices('/').any(|(at, _)| at > package && read(&format!("{}/Cargo.toml", &path[..at])).is_some())
}

fn hits(sources: &[(String, String)], names: &Names, cfgs: &Cfgs, read: &dyn Fn(&str) -> Option<String>) -> Vec<Hit> {
    let files: Vec<(&str, &str)> = sources
        .iter()
        .map(|(path, src)| (path.as_str(), src.as_str()))
        .filter(|(path, src)| has_a_name(names, path, src) || is_named_root(names, path))
        .filter(|(path, _)| !is_of_inner_package(path, read))
        .collect();
    let code = parallel::map(&files, |&(path, src)| Code::of(path, src, cfgs.get(path).map(Vec::as_slice).unwrap_or_default()));
    let code: Vec<Code> = code.into_iter().flatten().collect();
    let bound: HashSet<(&str, &str)> =
        code.iter().flat_map(|file| file.bound.iter().map(|(name, _)| (file.package.as_str(), name.as_str()))).collect();
    let roots: Vec<&Code> = code.iter().filter(|file| is_named_root(names, file.path)).collect();
    let mut found = vec![];
    for file in &code {
        // The library and a program can both have the module.
        let own: Vec<&Code> = roots.iter().copied().filter(|root| is_in_crate(root, file.path)).collect();
        let elsewhere = |name: &str| Elsewhere {
            binds: bound.contains(&(file.package.as_str(), name)),
            renames: !own.is_empty() && own.iter().all(|root| root.renamed.contains(name)),
        };
        let hit = |name: &String| file.hit(name, &elsewhere(name)).filter(|_| !is_for_build_script(file, name, read));
        found.extend(names[&file.package].iter().filter_map(hit));
    }
    found
}

/// The path of a file of the package under its `src`.
fn in_src<'a>(package: &str, path: &'a str) -> Option<&'a str> {
    path.strip_prefix(package)?.strip_prefix("/src/")
}

/// Whether the file in `src` is the root of a library or a program, where Cargo looks for one.
fn is_root(file: &str) -> bool {
    let of_program = |program: &str| match program.split_once('/') {
        Some((_, file)) => file == "main.rs",
        None => program.ends_with(".rs"),
    };
    matches!(file, "lib.rs" | "main.rs") || file.strip_prefix("bin/").is_some_and(of_program)
}

/// Whether the file at `path` is `root`, the root of a crate, or in a module that `root` has a `mod` for. A module
/// that both the `lib.rs` and the `main.rs` of a package have is in both.
fn is_in_crate(root: &Code, path: &str) -> bool {
    let (Some(of_root), Some(file)) = (in_src(&root.package, root.path), in_src(&root.package, path)) else { return false };
    // The modules of `src/bin/tool/main.rs` are in `src/bin/tool`.
    let folder = of_root.rsplit_once('/').map_or("", |(folder, _)| &of_root[..=folder.len()]);
    let has_module = || {
        let module = file.strip_prefix(folder)?.split('/').next()?;
        let module = module.strip_suffix(".rs").unwrap_or(module);
        Some(root.bound.iter().any(|(name, _)| name == module))
    };
    root.path == path || !is_root(file) && has_module() == Some(true)
}

/// What the files of the package tell about a name.
struct Elsewhere {
    /// One of them gives it to something else than the crate, which a `*` import can bring to another file.
    binds: bool,
    /// The root of the file's crate gives it to another crate with an `extern crate … as`, which reaches every
    /// module, and `::name` too.
    renames: bool,
}

/// A `use` or an `extern crate`, with the first name of each path and whether it starts with `::`.
struct Import {
    span: Span,
    /// Whether it is an `extern crate`, which goes by the names in the manifest alone.
    loads: bool,
    firsts: Vec<(String, bool)>,
}

/// The code of a file that ships.
struct Code<'a> {
    path: &'a str,
    src: &'a str,
    package: String,
    /// The masked text, with spaces for what does not ship.
    m: Vec<u8>,
    imports: Vec<Import>,
    /// The names that a `use` or a `mod` gives to something else than the crate of that name, each with the
    /// block that has the statement.
    bound: Vec<(String, Span)>,
    /// The names that an `extern crate … as` in the root of a crate gives to other crates, outside every module.
    renamed: BTreeSet<String>,
    /// The first name and the block of each `use` that ends with `*`.
    globs: Vec<(String, Span)>,
    /// The braces of each `mod name { … }`, which the names around it do not reach into.
    modules: Vec<Span>,
}

impl<'a> Code<'a> {
    /// `None` for a file that does not ship.
    fn of(path: &'a str, src: &'a str, cfgs: &[String]) -> Option<Code<'a>> {
        let m = shipped(&File::new(path, src), cfgs)?;
        let package = crate_of(path);
        let mut code = Code { path, src, package, m, imports: vec![], bound: vec![], renamed: BTreeSet::new(), globs: vec![], modules: vec![] };
        for at in words(&code.m, b"use", 0, code.m.len()) {
            let from = at + "use".len();
            // `impl Fn() + use<'a>` imports nothing.
            if code.m.get(skip_ws(&code.m, from)) != Some(&b'<') {
                code.import((at, statement_end(&code.m, from)));
            }
        }
        for at in words(&code.m, b"mod", 0, code.m.len()) {
            let (from, to) = name_at(&code.m, at + "mod".len());
            let name = String::from_utf8_lossy(&code.m[from..to]).into_owned();
            let block = code.block(at);
            code.bound.push((name, block));
            let open = skip_ws(&code.m, to);
            if let Some(close) = matching(&code.m, open).filter(|_| code.m[open] == b'{') {
                code.modules.push((open, close));
            }
        }
        for at in words(&code.m, b"crate", 0, code.m.len()) {
            if code.m[..at].trim_ascii_end().ends_with(b"extern") {
                code.extern_crate(at);
            }
        }
        Some(code)
    }

    /// Reads the `extern crate name;` or `extern crate name as other;` with its `crate` at `at`.
    fn extern_crate(&mut self, at: usize) {
        let from = at + "crate".len();
        let end = statement_end(&self.m, from);
        let text = norm_words(&self.m[from..end]);
        let (name, alias) = text.split_once(" as ").unwrap_or((&text, &text));
        if alias != name {
            let block = self.block(at);
            self.bound.push((alias.to_owned(), block));
            if enclosing_block(&self.m, at).is_none() && in_src(&self.package, self.path).is_some_and(is_root) {
                self.renamed.insert(alias.to_owned());
            }
        }
        self.imports.push(Import { span: (at, end), loads: true, firsts: vec![(name.to_owned(), true)] });
    }

    /// The block around `at`, or the whole file.
    fn block(&self, at: usize) -> Span {
        let open = enclosing_block(&self.m, at).map(|(open, _)| open);
        open.map_or((0, self.m.len()), |open| (open, matching(&self.m, open).unwrap_or(self.m.len())))
    }

    /// Reads the `use` at `span`.
    fn import(&mut self, span: Span) {
        let block = self.block(span.0);
        let mut firsts = vec![];
        for leaf in use_leaves(&norm_words(&self.m[span.0 + "use".len()..span.1])) {
            let (path, alias) = leaf.split_once(" as ").map_or((leaf.as_str(), None), |(path, alias)| (path, Some(alias)));
            let absolute = path.starts_with("::");
            let path = path.trim_start_matches("::").trim_end_matches("::self");
            let first = path.split("::").next().unwrap_or(path);
            let name = alias.unwrap_or_else(|| path.rsplit("::").next().unwrap_or(path));
            if name == "*" {
                if !absolute {
                    self.globs.push((first.to_owned(), block));
                }
            } else if name != first {
                // `use proptest::proptest;` leaves the name to the crate too.
                self.bound.push((name.to_owned(), block));
            }
            firsts.push((first.to_owned(), absolute));
        }
        self.imports.push(Import { span, loads: false, firsts });
    }

    /// The first use of the crate `name` that no comment allows.
    fn hit(&self, name: &str, elsewhere: &Elsewhere) -> Option<Hit> {
        let m = &self.m;
        let has = |&(from, to): &Span, at: usize| from <= at && at < to;
        // `use serde::prelude::*;` brings nothing that the package has.
        let is_own = |first: &str| matches!(first, "super" | "self" | "crate") || self.bound.iter().any(|(bound, _)| bound == first);
        let reaches = |block: &Span, at: usize| has(block, at) && !self.modules.iter().any(|module| block.0 < module.0 && has(module, at));
        let is_other = |at: usize| {
            self.bound.iter().any(|(bound, block)| bound == name && reaches(block, at))
                || elsewhere.binds && self.globs.iter().any(|(first, block)| reaches(block, at) && is_own(first))
        };
        let in_import = |at: usize| self.imports.iter().any(|import| has(&import.span, at));
        // Whether the name at `at` is the crate, after a `::` or without one.
        let is_crate = |at: usize, absolute: bool| !elsewhere.renames && (absolute || !is_other(at));
        let imports = |import: &&Import| {
            let is_crate = |absolute: bool| import.loads || is_crate(import.span.0, absolute);
            import.firsts.iter().any(|(first, absolute)| first == name && is_crate(*absolute))
        };
        let mut places: Vec<usize> = self.imports.iter().filter(imports).map(|import| import.span.0).collect();
        places.extend(
            words(m, name.as_bytes(), 0, m.len())
                .into_iter()
                .filter(|&at| starts_path(m, at, name.len()) && !in_import(at) && is_crate(at, m[..at].trim_ascii_end().ends_with(b"::"))),
        );
        places.sort_unstable();
        if places.is_empty() {
            return None;
        }
        let file = File::new(self.path, self.src);
        let allows = allows(self.src, &file.m);
        let note = format!("uses `{name}`, which {}/Cargo.toml has only for the tests", self.package);
        places
            .into_iter()
            .map(|at| file.hit(at, Rule::DevDependency, "", note.clone()))
            .find(|hit| !is_allowed(&allows, hit.rule, hit.first, hit.line))
    }
}

/// Whether the name at `at` is the first one of a path of several, also after a `::` that starts the path: not
/// `other::name::item`, `value.name::<T>()`, `$name::item` and the call `name::<T>()`.
fn starts_path(m: &[u8], at: usize, len: usize) -> bool {
    let colons = skip_ws(m, at + len);
    let head = m[..at].trim_ascii_end();
    let in_path = head.strip_suffix(b"::").is_some_and(|before| {
        // `&'a ::name::item` and `-> ::name::item` start a path, and `<T>::name::item` does not.
        before.last().is_some_and(|&c| is_ident(c) || c >= 0x80) || before.ends_with(b">") && !before.ends_with(b"->")
    });
    let goes_on = in_path || head.ends_with(b"$") || head.ends_with(b".") && !head.ends_with(b"..");
    !goes_on && m[colons..].starts_with(b"::") && m.get(skip_ws(m, colons + 2)) != Some(&b'<')
}

#[cfg(test)]
mod tests {
    use super::{Cfgs, all, dev_only, git, since};

    const MANIFEST: &str = "[package]\nname = \"vectorcraft-x\"\n\n[dependencies]\nserde = \"1\"\n\n[dev-dependencies]\n\
         vectorcraft-color = { workspace = true }\n";

    /// The place and the line of each hit in `files`, in a package `crates/x` with the manifest above. The folder
    /// `inner` in it is a package too.
    fn hits_in(files: &[(&str, &str)]) -> Vec<(String, usize)> {
        let gated = Cfgs::from([("crates/x/src/gated.rs".to_owned(), vec!["test".to_owned()])]);
        let sources: Vec<(String, String)> = files.iter().map(|(path, src)| (format!("crates/x/{path}"), (*src).to_owned())).collect();
        let read = |path: &str| ["crates/x/Cargo.toml", "crates/x/inner/Cargo.toml"].contains(&path).then(|| MANIFEST.to_owned());
        all(&sources, &gated, &read).into_iter().map(|hit| (hit.path["crates/x/".len()..].to_owned(), hit.line)).collect()
    }

    fn lines_in(src: &str) -> Vec<usize> {
        hits_in(&[("src/lib.rs", src)]).into_iter().map(|(_, line)| line).collect()
    }

    #[test]
    fn a_crate_of_the_tests_is_reported_in_code_that_ships() {
        for src in [
            "\nuse vectorcraft_color::{Color, Paint};\n",
            "\nuse {serde::Serialize, vectorcraft_color::Color};\n",
            "\nuse vectorcraft_color as color;\n",
            "\nextern crate vectorcraft_color;\n",
            "mod vectorcraft_color;\nextern crate vectorcraft_color as color;\n",
            "use vectorcraft_doc::vectorcraft_color;\nmod inner { fn f(c: vectorcraft_color::Color) {} }\n",
            "\nfn f(c: vectorcraft_color::Color) {}\n",
            "\nfn f() -> impl Fn() + use<> { || drop(vectorcraft_color::Color::BLACK) }\n",
            "\nfn f() -> ::vectorcraft_color::Color {}\n",
            "mod vectorcraft_color;\nuse ::vectorcraft_color::Color;\n",
            "mod vectorcraft_color;\nuse ::{serde::Serialize, vectorcraft_color::Color};\n",
            "fn f() { use vectorcraft_doc::vectorcraft_color; }\nfn g(c: vectorcraft_color::Color) {}\n",
            "fn f() {\n    let all = 0..vectorcraft_color::COUNT;\n}\n",
            "#[cfg(test)] mod tests { use vectorcraft_color::Color; }\nfn f(c: vectorcraft_color::Color) {}\n",
        ] {
            assert_eq!(lines_in(src), [2], "{src}");
        }
    }

    #[test]
    fn a_file_has_one_hit_for_each_crate() {
        let src = "use vectorcraft_color::Color;\nfn f(p: vectorcraft_color::Paint) {}\n";
        assert_eq!(hits_in(&[("src/a.rs", src), ("src/b.rs", src)]), [("src/a.rs".to_owned(), 1), ("src/b.rs".to_owned(), 1)]);
        // The next one takes the place of one that a comment allows.
        let allowed = format!("// test-lint: allow dev-dependency a macro of the tests takes it\n{src}");
        assert_eq!(lines_in(&allowed), [3]);
    }

    #[test]
    fn tests_and_code_that_does_not_ship_can_use_it() {
        let src = "use vectorcraft_color::Color;\n";
        for path in ["src/tests.rs", "tests/it/main.rs", "src/gated.rs", "build.rs", "examples/show.rs", "benches/speed.rs"] {
            assert_eq!(hits_in(&[(path, src)]).len(), 0, "{path}");
        }
        // `crates/x/inner` has its own manifest, and `crates/x/other` does not.
        assert_eq!(hits_in(&[("inner/src/lib.rs", src), ("other/src/lib.rs", src)]), [("other/src/lib.rs".to_owned(), 1)]);
        for src in [
            "#[cfg(test)]\nmod tests {\n    use vectorcraft_color::Color;\n}\n",
            "#[cfg(test)]\nuse vectorcraft_color::Color;\n",
            "#[cfg(all(test, unix))]\nfn f(c: vectorcraft_color::Color) {}\n",
            "/// Like [`vectorcraft_color::Color`].\nfn f() -> &'static str {\n    \"vectorcraft_color::Color\"\n}\n",
        ] {
            assert_eq!(lines_in(src).len(), 0, "{src}");
        }
    }

    #[test]
    fn a_name_for_something_else_is_not_the_crate() {
        for src in [
            "use vectorcraft_doc::vectorcraft_color;\nfn f(c: vectorcraft_color::Color) {}\n",
            "use vectorcraft_doc::{Node, vectorcraft_color::{self, Paint}};\nfn f(c: vectorcraft_color::Color) {}\n",
            "use vectorcraft_doc::color as vectorcraft_color;\nfn f(c: vectorcraft_color::Color) {}\n",
            "mod vectorcraft_color;\nfn f(c: vectorcraft_color::Color) {}\n",
            "extern crate vectorcraft_doc as vectorcraft_color;\nfn f(c: vectorcraft_color::Color) {}\n",
            "mod inner {\n    use vectorcraft_doc::vectorcraft_color;\n    fn f(c: vectorcraft_color::Color) {}\n}\n",
            "use vectorcraft_doc::vectorcraft_color;\nmod inner {\n    use super::*;\n    fn f(c: vectorcraft_color::Color) {}\n}\n",
            "mod vectorcraft_color;\nuse {::serde::Serialize, vectorcraft_color::Color};\n",
            "fn f(c: vectorcraft_doc::vectorcraft_color::Color) {}\n",
            "fn f() {\n    vectorcraft_color::<u8>();\n    let vectorcraft_color = 1;\n}\n",
        ] {
            assert_eq!(lines_in(src).len(), 0, "{src}");
        }
    }

    /// An `extern crate … as` in the root gives its name in every module of that library or program.
    #[test]
    fn a_crate_that_the_root_renames_reaches_its_modules() {
        const RENAMES: &str = "extern crate vectorcraft_doc as vectorcraft_color;\n";
        let uses = "\nfn f(c: vectorcraft_color::Color) {}\n";
        for used in ["fn f(c: vectorcraft_color::Color) {}", "use vectorcraft_color::Color;", "use ::vectorcraft_color::Color;"] {
            assert_eq!(lines_in(&format!("{RENAMES}mod inner {{\n    {used}\n}}\n")).len(), 0, "{used}");
        }
        let renames = format!("{RENAMES}mod child;\n");
        for (root, file, hits) in [
            ("src/lib.rs", "src/child/part.rs", 0),
            ("src/main.rs", "src/child.rs", 0),
            ("src/bin/tool/main.rs", "src/bin/tool/child.rs", 0),
            // A module of another crate, another program, and a file that is no root.
            ("src/lib.rs", "src/cli.rs", 1),
            ("src/lib.rs", "src/main.rs", 1),
            ("src/lib.rs", "src/bin/tool.rs", 1),
            ("src/bin/tool/main.rs", "src/child.rs", 1),
            ("src/bin/tool/main.rs", "src/bin/other/child.rs", 1),
            ("src/other.rs", "src/child.rs", 1),
        ] {
            let found = hits_in(&[(root, renames.as_str()), (file, uses)]);
            assert_eq!(found, vec![(file.to_owned(), 2); hits], "{root}: {file}");
        }
        // The library and the program have the module, and one of them does not rename the crate.
        for (program, hits) in [("mod child;\n", 1), (renames.as_str(), 0)] {
            let found = hits_in(&[("src/lib.rs", renames.as_str()), ("src/main.rs", program), ("src/child.rs", uses)]);
            assert_eq!(found, vec![("src/child.rs".to_owned(), 2); hits], "{program}");
        }
        // In a module or a function the name reaches that far.
        let within = format!("mod inner {{\n{RENAMES}}}\nfn f(c: vectorcraft_color::Color) {{}}\n");
        assert_eq!(lines_in(&within), [4]);
        // The crate of the tests under its own name is still loaded.
        assert_eq!(lines_in(&format!("{RENAMES}extern crate vectorcraft_color as other;\n")), [2]);
    }

    #[test]
    fn a_glob_can_bring_the_name_from_another_file() {
        let parent = ("src/lib.rs", "use vectorcraft_doc::vectorcraft_color;\nmod child;\n");
        let with_glob = ("src/child.rs", "use super::*;\nfn f(c: vectorcraft_color::Color) {}\n");
        let without = ("src/child.rs", "use super::Node;\nfn f(c: vectorcraft_color::Color) {}\n");
        assert_eq!(hits_in(&[parent, with_glob]).len(), 0);
        assert_eq!(hits_in(&[parent, without]), [("src/child.rs".to_owned(), 2)]);
        let from_crate = ("src/child.rs", "use serde::prelude::*;\nfn f(c: vectorcraft_color::Color) {}\n");
        assert_eq!(hits_in(&[parent, from_crate]), [("src/child.rs".to_owned(), 2)]);
        // Nothing in the package gives the name to something else.
        assert_eq!(hits_in(&[with_glob]), [("src/child.rs".to_owned(), 2)]);
    }

    #[test]
    fn a_module_of_the_build_script_can_use_the_crates_of_the_script() {
        let src = "use vectorcraft_color::Color;\n".to_owned();
        let sources = ["build/cut.rs", "src/cut.rs"].map(|path| (format!("crates/x/{path}"), src.clone()));
        let paths = |manifest: String| all(&sources, &Cfgs::new(), &|path| (path == "crates/x/Cargo.toml").then(|| manifest.clone())).into_iter();
        let with_script = format!("{MANIFEST}\n[build-dependencies]\nvectorcraft-color = \"1\"\n");
        assert_eq!(paths(with_script).map(|hit| hit.path).collect::<Vec<_>>(), ["crates/x/src/cut.rs"]);
        assert_eq!(paths(MANIFEST.to_owned()).map(|hit| hit.path).collect::<Vec<_>>(), ["crates/x/build/cut.rs", "crates/x/src/cut.rs"]);
    }

    #[test]
    fn a_change_of_the_manifest_or_of_another_file_counts() {
        let repo = tempfile::Builder::new().prefix("test-lint-dev-dependency-").tempdir().unwrap();
        let root = repo.path();
        let write = |path: &str, text: &str| {
            std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            std::fs::write(root.join(path), text).unwrap();
        };
        let files = ["crates/x/src/lib.rs", "crates/x/src/uses.rs", "crates/y/src/lib.rs"].map(str::to_owned);
        let uses = "use vectorcraft_color::Color;\n";
        write("crates/x/Cargo.toml", &MANIFEST.replace("[dev-dependencies]\n", ""));
        write("crates/y/Cargo.toml", MANIFEST);
        for (path, src) in files.iter().zip(["mod uses;\n", uses, uses]) {
            write(path, src);
        }
        git(root, &["init", "--quiet"]).unwrap();
        git(root, &["add", "-A"]).unwrap();
        let tree = git(root, &["write-tree"]).unwrap();
        let paths = || since(root, tree.trim(), &files).unwrap().into_iter().map(|hit| hit.path).collect::<Vec<_>>();
        assert_eq!(paths(), [""; 0], "nothing changed");
        write("crates/x/Cargo.toml", MANIFEST);
        assert_eq!(paths(), ["crates/x/src/uses.rs"], "the crate is only for the tests now");
        write("crates/y/src/new.rs", "fn new() {}\n");
        assert_eq!(paths(), ["crates/x/src/uses.rs", "crates/y/src/lib.rs"], "a new file in the package");
    }

    #[test]
    fn the_manifest_tells_which_crates_only_the_tests_have() {
        let only = |manifest: &str| dev_only(manifest).into_iter().collect::<Vec<_>>();
        assert_eq!(only(MANIFEST), ["vectorcraft_color"]);
        assert_eq!(only("[dev-dependencies.a-b]\nversion = \"1\"\nfeatures = [\n  \"c\",\n]\n"), ["a_b"]);
        assert_eq!(only("[target.'cfg(unix)'.dev-dependencies]\na.workspace = true\nb = \"1\" # b\n"), ["a", "b"]);
        assert_eq!(
            only("[dev-dependencies . a-b]\nversion = \"1\"\n[ target . 'cfg(all(unix, test))' . dev-dependencies ]\nc . workspace = true\n"),
            ["a_b", "c"]
        );
        assert_eq!(only("[dependencies . a]\nversion = \"1\"\n[dev-dependencies]\na . workspace = true\n"), [""; 0]);
        // A build script has crates of its own.
        assert_eq!(only("[build-dependencies]\na = \"1\"\n[dev-dependencies]\na = \"1\"\n"), ["a"]);
        for also in ["[dependencies]\na = \"1\"\n", "[dependencies.a]\noptional = true\n", "[target.'cfg(windows)'.dependencies]\na = \"1\"\n"] {
            assert_eq!(only(&format!("{also}[dev-dependencies]\na = \"1\"\n")), [""; 0], "{also}");
        }
        for own in ["[package]\nname = \"a-b\"\n", "[package]\nname = \"c\"\n[lib]\nname = \"a_b\"\n"] {
            assert_eq!(only(&format!("{own}[dev-dependencies]\na-b = {{ path = \".\" }}\n")), [""; 0], "{own}");
        }
    }
}
