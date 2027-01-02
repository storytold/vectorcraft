//! The `test-only-fn` rule: a `pub(crate)` function that only test code still uses.
//!
//! A change that takes the last call of `pub(crate) fn run_raw` out of the code that ships leaves the
//! function to the tests of the crate. The tests still build, and the build without them fails on
//! `dead_code`.
//!
//! The rule reads the crates of the changed files. It reports a function with `pub(crate)`, `pub(super)` or
//! `pub(in …)` whose name the test code of the crate has and the code that ships has nowhere but after `fn`,
//! when the change adds the function, narrows its `pub`, or takes its name out of the code that ships. Two
//! functions of one name count as one, so a use of either keeps both. A name in a text such as
//! `#[serde(default = "name")]` is a use.
//!
//! These are not reported: a function that a `cfg` with `test` keeps out of some builds, as
//! `#[cfg(any(test, feature = "testing"))]` does, one with `#[allow(dead_code)]` on it or around it, also in a
//! file above its own, and a private one, which can be a method of a trait. The rule reads the `allow`s of
//! files above only from the work tree, so it misses a function that loses that allowance when the change
//! removes the `allow` or its file.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::loaded::LintsOff;
use super::loops::{shipped, test_only, without_tests};
use super::types::{DEAD_CODE, WARNINGS, turned_off};
use super::{
    File, Hit, Rule, allows, before_name, cached_read, cfgs_at, changed_files, crate_of, discover_path_overrides, is_allowed, is_ident, is_test_file,
    module_cfgs, parallel, read_all, read_small, texts_at, with_root_routes, words,
};

/// The names in a file.
struct Names<'a> {
    path: &'a str,
    src: &'a str,
    of_crate: String,
    /// The ones in code that ships, less those after a `fn`.
    used: HashSet<&'a str>,
    /// The ones in test code, less those after a `fn`.
    tested: HashSet<&'a str>,
    /// The functions that the rule is about, each with where its name is.
    restricted: Vec<(&'a str, usize)>,
}

/// The functions that the change since `base` leaves to the tests. `files` are the scanned files of the work
/// tree, and `lints_off` the lints that the files above each one turn off.
pub(super) fn since(root: &Path, base: &str, files: &[String], lints_off: &LintsOff) -> Result<Vec<Hit>, String> {
    let changed = changed_files(root, base)?;
    let crates: BTreeSet<String> = changed.iter().map(|path| crate_of(path)).collect();
    let own: Vec<String> = files.iter().filter(|path| crates.contains(&crate_of(path))).cloned().collect();
    let mut before = texts_at(root, base, &changed.iter().cloned().collect::<Vec<_>>())?;
    let read = cached_read(|path| read_small(root, path));
    let read_old = cached_read(|path| if changed.contains(path) { before.get(path).cloned() } else { read(path) });
    // The modules that `tree` loads, the work tree without a name, whose files are `files`.
    let inherited = |paths: &mut dyn Iterator<Item = &String>, tree: Option<&str>, files: &[String], read: &dyn Fn(&str) -> Option<String>| {
        let shipping: Vec<String> = paths.filter(|path| !is_test_file(path)).cloned().collect();
        Ok::<_, String>(module_cfgs(&shipping, read, &with_root_routes(discover_path_overrides(root, tree, read)?, files)))
    };
    let cfgs = inherited(&mut own.iter(), None, files, &read)?;
    let unchanged = || own.iter().filter(|path| !changed.contains(*path));
    let old_files: Vec<String> = files.iter().filter(|path| !changed.contains(*path)).chain(before.keys()).cloned().collect();
    let old_cfgs = inherited(&mut unchanged().chain(before.keys()), Some(base), &old_files, &read_old)?;
    // The change of a `mod` can keep the code of an unchanged file to the tests.
    let regated: Vec<(String, String)> =
        unchanged().filter(|path| cfgs.get(*path) != old_cfgs.get(*path)).filter_map(|path| Some((path.clone(), read(path)?))).collect();
    drop(read_old);
    before.extend(regated);
    Ok(newly_left(&read_all(root, &own)?, &before, &changed, (&cfgs, &old_cfgs), lints_off))
}

/// Every function of `sources` that only tests use.
pub(super) fn all(sources: &[(String, String)], cfgs: &HashMap<String, Vec<String>>, lints_off: &LintsOff) -> Vec<Hit> {
    let names = names(sources.iter().map(|(path, src)| (path.as_str(), src.as_str())).collect(), cfgs, lints_off);
    left_to_tests(&names).into_iter().filter_map(|(file, name, at)| hit(file, name, at)).collect()
}

/// The `cfg` predicates that the module of each file inherits.
type Cfgs = HashMap<String, Vec<String>>;

/// The functions of `sources`, the files of whole crates, that only tests use since the change of the files
/// `changed`. `before` holds the old texts of these, and the files whose `cfg`s the change replaces: `cfgs`
/// are the new ones and `old_cfgs` the old ones.
fn newly_left(
    sources: &[(String, String)],
    before: &HashMap<String, String>,
    changed: &BTreeSet<String>,
    (cfgs, old_cfgs): (&Cfgs, &Cfgs),
    lints_off: &LintsOff,
) -> Vec<Hit> {
    let now = names(sources.iter().map(|(path, src)| (path.as_str(), src.as_str())).collect(), cfgs, lints_off);
    let old = names(before.iter().map(|(path, src)| (path.as_str(), src.as_str())).collect(), old_cfgs, lints_off);
    let is_new = |&(file, name, _): &(&Names, &str, usize)| {
        let of_crate = || old.iter().filter(|old| old.of_crate == file.of_crate);
        // A function that becomes restricted or starts shipping counts as added.
        let was_there = (!changed.contains(file.path) && !before.contains_key(file.path))
            || of_crate().any(|old| old.restricted.iter().any(|&(old, _)| old == name));
        !was_there || of_crate().any(|old| old.used.contains(name))
    };
    left_to_tests(&now).into_iter().filter(is_new).filter_map(|(file, name, at)| hit(file, name, at)).collect()
}

fn names<'a>(files: Vec<(&'a str, &'a str)>, cfgs: &HashMap<String, Vec<String>>, lints_off: &LintsOff) -> Vec<Names<'a>> {
    parallel::map(&files, |&(path, src)| Names::of(path, src, cfgs.get(path).map(Vec::as_slice).unwrap_or_default(), lints_off))
}

/// The functions whose names the test code of their crate has and the rest of the crate does not.
fn left_to_tests<'n, 'a>(names: &'n [Names<'a>]) -> Vec<(&'n Names<'a>, &'a str, usize)> {
    let mut by_crate: HashMap<&str, Vec<&Names>> = HashMap::new();
    for file in names {
        by_crate.entry(&file.of_crate).or_default().push(file);
    }
    let mut found = vec![];
    for file in names {
        let of_crate = &by_crate[file.of_crate.as_str()];
        for &(name, at) in &file.restricted {
            if of_crate.iter().any(|other| other.used.contains(name)) || !of_crate.iter().any(|other| other.tested.contains(name)) {
                continue;
            }
            let in_text = format!("{name}\"");
            if !of_crate.iter().any(|other| other.src.contains(&in_text)) {
                found.push((file, name, at));
            }
        }
    }
    found
}

/// The hit for the function `name` at `at`, unless a comment allows it.
fn hit(names: &Names, name: &str, at: usize) -> Option<Hit> {
    let file = File::new(names.path, names.src);
    let hit = file.hit(at, Rule::TestOnlyFn, "", format!("only test code uses `{name}`"));
    (!is_allowed(&allows(names.src, &file.m), hit.rule, hit.first, hit.line)).then_some(hit)
}

impl<'a> Names<'a> {
    fn of(path: &'a str, src: &'a str, cfgs: &[String], lints_off: &LintsOff) -> Names<'a> {
        let file = File::new(path, src);
        let m = file.m.as_slice();
        let is_test = is_test_file(path) || cfgs.iter().any(|pred| test_only(pred));
        let ships = if path.starts_with("xtask/src/") && !is_test { Some(without_tests(&file)) } else { shipped(&file, cfgs) };
        // A build script and an example use what they name.
        let code = ships.as_deref().unwrap_or(if is_test { &[] } else { m });
        let has_lint = DEAD_CODE.iter().chain(WARNINGS).any(|lint| src.contains(*lint));
        let in_some_tests = |pred: &str| !words(pred.as_bytes(), b"test", 0, pred.len()).is_empty();
        let is_partly_test = cfgs.iter().any(|pred| in_some_tests(pred));
        let mut names = Names { path, src, of_crate: crate_of(path), used: HashSet::new(), tested: HashSet::new(), restricted: vec![] };
        let mut at = 0;
        while at < m.len() {
            let len = m[at..].iter().take_while(|&&c| is_ident(c)).count();
            if len == 0 {
                at += 1;
                continue;
            }
            // `r#run` is another way to write the name `run`.
            if m[at..].starts_with(b"r#") && m.get(at + 2).copied().is_some_and(is_ident) {
                at += 2;
                continue;
            }
            let name = &src[at..at + len];
            let is_code = code.get(at) == Some(&m[at]);
            match after_fn(before_name(m, at)) {
                None if is_code => {
                    names.used.insert(name);
                }
                None => {
                    names.tested.insert(name);
                }
                Some(head) => {
                    let is_left_out = || {
                        is_partly_test
                            || cfgs_at(&file.cfgs, at).iter().any(|(pred, ..)| in_some_tests(pred))
                            || (has_lint && turned_off(m, DEAD_CODE, at))
                            || lints_off.covers(path, m, DEAD_CODE, at)
                    };
                    if is_code && ships.is_some() && is_restricted(head) && !is_left_out() {
                        names.restricted.push((name, at));
                    }
                }
            }
            at += len;
        }
        names
    }
}

/// The code before the `fn` that `before` ends with.
fn after_fn(before: &[u8]) -> Option<&[u8]> {
    without_word(before, b"fn")
}

/// `text` without the word that it ends with, when that is `word`.
fn without_word<'t>(text: &'t [u8], word: &[u8]) -> Option<&'t [u8]> {
    let rest = text.trim_ascii_end().strip_suffix(word)?;
    (!rest.last().copied().is_some_and(is_ident)).then_some(rest)
}

/// Whether the text before a `fn` ends with a visibility such as `pub(crate)`, also with a `const`, an `async`,
/// an `unsafe` or an `extern "C"` between them.
fn is_restricted(mut head: &[u8]) -> bool {
    loop {
        head = head.trim_ascii_end();
        if let Some(abi) = head.strip_suffix(b"\"") {
            head = &abi[..abi.iter().rposition(|&c| c == b'"').unwrap_or(0)];
        }
        match [b"const".as_slice(), b"async".as_slice(), b"unsafe".as_slice(), b"extern".as_slice()].iter().find_map(|word| without_word(head, word))
        {
            Some(rest) => head = rest,
            None => break,
        }
    }
    let Some(inside) = head.strip_suffix(b")") else { return false };
    inside.iter().rposition(|&c| c == b'(').is_some_and(|open| without_word(&inside[..open], b"pub").is_some())
}

#[cfg(test)]
mod tests {
    use super::super::loaded::Modules;
    use super::super::{finish, git, is_scanned, mask};
    use super::*;

    const LIB: &str = "crates/x/src/lib.rs";
    const MENU: &str = "crates/x/src/menu.rs";
    const TESTS: &str = "crates/x/src/tests.rs";

    /// A function that a test and the code that ships use.
    const RUN: &str = "pub(crate) fn run_raw(n: u8) -> u8 {\n    n\n}\n";
    const CALLS: &str = "mod menu;\npub fn expand() -> u8 {\n    menu::run_raw(1)\n}\n";
    const TESTED: &str = "#[test]\nfn runs() {\n    assert_eq!(crate::menu::run_raw(2), 2);\n}\n";

    fn owned(files: &[(&str, &str)]) -> Vec<(String, String)> {
        files.iter().map(|(path, src)| ((*path).to_owned(), (*src).to_owned())).collect()
    }

    /// The hits when the files of `before` change to those of `now`, which are all of the crate.
    fn found(before: &[(&str, &str)], now: &[(&str, &str)]) -> Vec<Hit> {
        let changed = now.iter().chain(before).filter(|file| !(before.contains(file) && now.contains(file)));
        let changed: BTreeSet<String> = changed.map(|(path, _)| (*path).to_owned()).collect();
        let old = owned(before).into_iter().filter(|(path, _)| changed.contains(path)).collect();
        newly_left(&owned(now), &old, &changed, (&HashMap::new(), &HashMap::new()), &LintsOff::default())
    }

    fn places(hits: &[Hit]) -> Vec<(&str, usize)> {
        hits.iter().map(|h| (h.path.as_str(), h.line)).collect()
    }

    #[test]
    fn a_function_that_loses_its_last_use_outside_tests_is_reported() {
        let before = [(LIB, CALLS), (MENU, RUN), (TESTS, TESTED)];
        assert_eq!(places(&found(&before, &before)), []);
        let expand = "mod menu;\npub fn expand() -> u8 {\n    1\n}\n";
        let hits = found(&before, &[(LIB, expand), (MENU, RUN), (TESTS, TESTED)]);
        assert_eq!(places(&hits), [(MENU, 1)], "the change does not touch the function");
        assert_eq!(hits[0].note, "only test code uses `run_raw`");
        // The code that used it is gone with its file, or only the tests of the file still have it.
        assert_eq!(places(&found(&before, &[(MENU, RUN), (TESTS, TESTED)])), [(MENU, 1)]);
        let inline = format!("{expand}#[cfg(test)]\nmod inner {{\n    fn runs() -> u8 {{\n        crate::menu::run_raw(1)\n    }}\n}}\n");
        assert_eq!(places(&found(&before, &[(LIB, &inline), (MENU, RUN)])), [(MENU, 1)]);
    }

    #[test]
    fn a_function_that_only_xtask_tests_use_is_reported() {
        let main = "xtask/src/main.rs";
        let menu = "xtask/src/menu.rs";
        let before = [(main, CALLS), (menu, RUN)];
        let after = format!("mod menu;\n#[cfg(test)]\nmod tests {{\n{TESTED}}}\n");
        assert_eq!(places(&found(&before, &[(main, &after), (menu, RUN)])), [(menu, 1)]);
    }

    #[test]
    fn a_new_function_that_only_tests_use_is_reported() {
        let old = [(LIB, "mod menu;\n"), (MENU, ""), (TESTS, "")];
        for head in ["pub(crate) fn", "pub(super) const fn", "pub(in crate::menu) async unsafe fn", "pub (crate) unsafe extern \"C\" fn"] {
            let run = RUN.replace("pub(crate) fn", head);
            assert_eq!(places(&found(&old, &[(LIB, "mod menu;\n"), (MENU, &run), (TESTS, TESTED)])), [(MENU, 1)], "{head}");
        }
        let run = format!("#![allow(unused)]\n#[deny(dead_code)]\n{RUN}");
        assert_eq!(places(&found(&old, &[(LIB, "mod menu;\n"), (MENU, &run), (TESTS, TESTED)])), [(MENU, 3)]);
        for (case, run, tested) in [
            ("the function is public", RUN.replace("pub(crate)", "pub"), TESTED),
            ("it is private", RUN.replace("pub(crate) ", ""), TESTED),
            ("no test uses it", RUN.to_owned(), ""),
            ("a cfg gives it to tests", format!("#[cfg(any(test, feature = \"testing\"))]\n{RUN}"), TESTED),
            ("only tests have it", format!("#[cfg(test)]\n{RUN}"), TESTED),
            ("the lint is off", format!("#[allow(dead_code)]\n{RUN}"), TESTED),
            ("an attribute names it", format!("{RUN}#[serde(default = \"menu::run_raw\")]\nstruct A;\n"), TESTED),
            ("a macro uses it", format!("{RUN}macro_rules! run {{\n    () => {{ run_raw(1) }};\n}}\n"), TESTED),
            ("a comment allows it", format!("// test-lint: allow test-only-fn the next change uses it\n{RUN}"), TESTED),
        ] {
            assert_eq!(places(&found(&old, &[(LIB, "mod menu;\n"), (MENU, &run), (TESTS, tested)])), [], "{case}");
        }
        let wide = RUN.replace("pub(crate)", "pub");
        let public = [(LIB, "mod menu;\n"), (MENU, wide.as_str()), (TESTS, TESTED)];
        let narrowed = [(LIB, "mod menu;\n"), (MENU, RUN), (TESTS, TESTED)];
        assert_eq!(places(&found(&public, &narrowed)), [(MENU, 1)], "the function was public");
        // It moves from one file to another.
        let moved = [(LIB, "mod menu;\n"), (MENU, RUN), (TESTS, TESTED)];
        assert_eq!(places(&found(&[(LIB, RUN), (MENU, ""), (TESTS, TESTED)], &moved)), []);
    }

    #[test]
    fn a_raw_name_is_the_name_after_its_prefix() {
        let old = [(LIB, CALLS), (MENU, RUN), (TESTS, TESTED)];
        let raw = |src: &str| src.replace("run_raw", "r#run_raw");
        let (declared, used, tested) = (raw(RUN), raw(CALLS), raw(TESTED));
        let unused = "mod menu;\npub fn expand() -> u8 {\n    1\n}\n";
        for menu in [RUN, &declared] {
            for tests in [TESTED, &tested] {
                assert_eq!(places(&found(&old, &[(LIB, unused), (MENU, menu), (TESTS, tests)])), [(MENU, 1)], "{menu}{tests}");
                assert_eq!(places(&found(&old, &[(LIB, &used), (MENU, menu), (TESTS, tests)])), [], "{menu}{tests}");
            }
        }
    }

    #[test]
    fn a_comment_and_a_function_of_another_crate_are_no_use() {
        let old = [(LIB, CALLS), (MENU, RUN), (TESTS, TESTED)];
        let other = ("crates/y/src/lib.rs", "pub fn run_raw() {}\npub fn b() {\n    run_raw();\n}\n");
        let noted = "mod menu;\n// menu::run_raw(1)\n";
        assert_eq!(places(&found(&old, &[(LIB, noted), (MENU, RUN), (TESTS, TESTED), other])), [(MENU, 1)]);
        // A build script is no test.
        let script = ("crates/x/build.rs", "fn main() {\n    menu::run_raw(1);\n}\n");
        assert_eq!(places(&found(&old, &[(LIB, noted), (MENU, RUN), (TESTS, TESTED), script])), []);
    }

    #[test]
    fn the_text_before_a_function_gives_its_visibility() {
        let read = |head: &str| after_fn(&mask(head)).is_some_and(is_restricted);
        assert!(read("}\npub(crate) fn ") && read("pub(super) unsafe extern \"C\" fn"));
        assert!(!read("pub fn") && !read("fn") && !read("call(a) fn") && !read("pub(crate) my_fn"));
    }

    #[test]
    fn a_function_in_a_module_that_starts_shipping_is_reported() {
        let before = owned(&[(LIB, "#[cfg(test)]\nmod menu;\n"), (MENU, RUN)]).into_iter().collect();
        let now = owned(&[(LIB, "mod menu;\n"), (MENU, RUN), (TESTS, TESTED)]);
        let changed = BTreeSet::from([LIB.to_owned()]);
        let old_cfgs = HashMap::from([(MENU.to_owned(), vec!["test".to_owned()])]);
        let hits = newly_left(&now, &before, &changed, (&HashMap::new(), &old_cfgs), &LintsOff::default());
        assert_eq!(places(&hits), [(MENU, 1)]);
    }

    #[test]
    fn the_change_is_read_from_git() {
        let repo = tempfile::Builder::new().prefix("test-lint-unused-").tempdir().unwrap();
        let root = repo.path();
        std::fs::create_dir_all(root.join("crates/x/src")).unwrap();
        // The module is test code by the `cfg` of its declaration.
        let lib = CALLS.replace("mod menu;\n", "mod menu;\n#[cfg(test)]\nmod checks;\n");
        for (path, src) in [(LIB, lib.as_str()), (MENU, RUN), ("crates/x/src/checks.rs", TESTED)] {
            std::fs::write(root.join(path), src).unwrap();
        }
        git(root, &["init", "--quiet"]).unwrap();
        git(root, &["add", "-A"]).unwrap();
        let tree = git(root, &["write-tree"]).unwrap();
        let files: Vec<String> = crate::repo_files(root).unwrap().into_iter().filter(|path| is_scanned(path)).collect();
        let found = |tree: &str, files: &[String]| since(root, tree, files, &LintsOff::default()).unwrap();
        assert_eq!(places(&found(&tree, &files)), []);
        let unused = lib.replace("menu::run_raw(1)", "1");
        std::fs::write(root.join(LIB), &unused).unwrap();
        let hits = found(&tree, &files);
        assert_eq!(places(&hits), [(MENU, 1)]);
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("test-only-fn: remove the function"), "{failed}");
        // The file above turns the lint off for the module.
        let manifest = "crates/x/Cargo.toml";
        std::fs::write(root.join(manifest), "[package]\nname = \"x\"\n").unwrap();
        std::fs::write(root.join(LIB), format!("#[allow(dead_code)]\n{unused}")).unwrap();
        let lints_off = Modules::read(root, &[manifest.to_owned()], &files).unwrap().lints_off();
        assert_eq!(places(&since(root, &tree, &files, &lints_off).unwrap()), []);
        // The module that uses the function becomes test code, without a change of its file.
        let uses = "crates/x/src/uses.rs";
        let gate = |cfg: &str| format!("mod menu;\n#[cfg(test)]\nmod checks;\n{cfg}mod uses;\n");
        std::fs::write(root.join(LIB), gate("")).unwrap();
        std::fs::write(root.join(uses), CALLS.replace("mod menu;\n", "")).unwrap();
        git(root, &["add", "-A"]).unwrap();
        let tree = git(root, &["write-tree"]).unwrap();
        let files = [files, vec![uses.to_owned()]].concat();
        assert_eq!(places(&found(&tree, &files)), []);
        std::fs::write(root.join(LIB), gate("#[cfg(test)]\n")).unwrap();
        assert_eq!(places(&found(&tree, &files)), [(MENU, 1)]);
    }

    #[test]
    fn a_path_attribute_that_the_change_removes_counts_for_the_old_modules() {
        let repo = tempfile::Builder::new().prefix("test-lint-old-path-").tempdir().unwrap();
        let root = repo.path();
        let (menu, parts) = ("crates/x/src/parts/menu.rs", "crates/x/src/parts/mod.rs");
        std::fs::create_dir_all(root.join("crates/x/src/parts")).unwrap();
        // The function is in test code by the `cfg` of the declaration with the `path`.
        let old = "#[cfg(test)]\n#[path = \"parts/menu.rs\"]\nmod menu;\n#[cfg(test)]\nmod tests;\n";
        for (path, src) in [(LIB, old), (menu, RUN), (TESTS, TESTED)] {
            std::fs::write(root.join(path), src).unwrap();
        }
        git(root, &["init", "--quiet"]).unwrap();
        git(root, &["add", "-A"]).unwrap();
        let tree = git(root, &["write-tree"]).unwrap();
        // No file of the work tree has a `path` any more, and the function ships.
        std::fs::write(root.join(LIB), "mod parts;\n#[cfg(test)]\nmod tests;\n").unwrap();
        std::fs::write(root.join(parts), "pub(crate) mod menu;\n").unwrap();
        let files: Vec<String> = crate::repo_files(root).unwrap().into_iter().filter(|path| is_scanned(path)).collect();
        assert!(files.iter().any(|path| path == parts), "{files:?}");
        assert_eq!(places(&since(root, &tree, &files, &LintsOff::default()).unwrap()), [(menu, 1)]);
    }
}
