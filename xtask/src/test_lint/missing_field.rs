//! The `missing-field` rule: a struct, or a variant of an enum, written without a field that a change adds
//! to it.
//!
//! The compiler refuses `Shape { w, h }` after `Shape` gets a field `r`. It does not see this before a push
//! in code that the local build leaves out, such as the tests of another crate, or when the field is on the
//! main branch only and the change adds the initializer.
//!
//! The rule compares the declarations of the changed files with their text at the base, and checks each
//! `Shape { … }` of the workspace, a pattern too, that has no `..`. Outside GitHub Actions it also compares
//! them between the merge base and `upstream/main` or `origin/main`, and checks the ones that the change adds.
//!
//! Types are told apart by their names and fields: the rule reports an initializer that has every older
//! field and none that the type never had. It leaves out one that fits another type of the name, a
//! declaration that moved to another file, a name that a file declares twice, and one whose path leads to a
//! crate outside the workspace. It reads a variant only after the name of its enum (`Kind::Sized { … }`). It
//! knows another name of a type (`use shape::Shape as S;` or `type S = Shape;`) within the block or file that declares it.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::Path;

use super::flow::{path_start, type_path};
use super::missing_param::imports_at;
use super::shared_process::{enclosing_brace, type_head};
use super::types::{after_attributes, declared, fields, name_len};
use super::{
    File, Hit, Lines, Rule, allows, angle_end, changed_files, enclosing_open, git, is_allowed, is_ident, is_scanned, line_diff, mask, matching,
    moved_code, norm, parallel, read_all, skip_ws, split_args, statement_end, texts_at, words,
};

/// The most names that one `git grep` looks for.
const NAMES: usize = 200;

/// The fields of a type: the name of each, and whether a `cfg` leaves it out of some builds.
type Fields = Vec<(String, bool)>;

/// A type that gets new fields.
#[derive(Debug, PartialEq, Eq)]
struct Grown {
    /// `Shape`, or `Kind::Sized` for a variant.
    name: String,
    path: String,
    /// The new fields.
    new: Vec<String>,
    /// The older ones that an initializer has to have.
    kept: BTreeSet<String>,
    /// Every field before and after the change.
    known: BTreeSet<String>,
}

/// An initializer or a pattern without a field of `types[of]`.
struct Lacking {
    of: usize,
    given: BTreeSet<String>,
    hit: Hit,
}

/// The initializers without a field that the change since `base` adds, or that the main branch has.
pub(super) fn since(root: &Path, base: &str) -> Result<Vec<Hit>, String> {
    let is_merged = std::env::var_os("GITHUB_ACTIONS").is_some();
    since_in(root, base, is_merged)
}

/// [`since`] in a work tree that has the main branch merged when `is_merged` is true.
fn since_in(root: &Path, base: &str, is_merged: bool) -> Result<Vec<Hit>, String> {
    let mut hits = added(root, base)?;
    if !is_merged && let Some(main) = main_branch(root) {
        hits.extend(on_main(root, main)?);
        // One initializer can lack a field of the change and a field of the main branch.
        hits.sort();
    }
    Ok(hits)
}

/// The main branch that the work tree has a commit in common with: the one of `upstream`, or of `origin`.
fn main_branch(root: &Path) -> Option<&'static str> {
    ["upstream/main", "origin/main"].into_iter().find(|main| git(root, &["merge-base", "HEAD", main]).is_ok())
}

/// The initializers of the work tree without a field that the change since `base` adds.
fn added(root: &Path, base: &str) -> Result<Vec<Hit>, String> {
    let changed: Vec<String> = changed_files(root, base)?.into_iter().filter(|path| root.join(path).is_file()).collect();
    let before = texts_at(root, base, &changed)?;
    let types = grown(&before, &read_all(root, &changed)?);
    let sources = read_all(root, &naming(root, &types.iter().collect::<Vec<_>>()))?;
    let note = |grown: &Grown| format!("`{}` needs {} ({})", grown.name, listed(&grown.new), grown.path);
    lacking(root, &types, &sources, &note, &|_, _, _| true)
}

/// The initializers that the change adds without a field that `main` has and the merge base does not.
fn on_main(root: &Path, main: &str) -> Result<Vec<Hit>, String> {
    let base = git(root, &["merge-base", "HEAD", main])?;
    let own: Vec<String> = changed_files(root, &base)?.into_iter().filter(|path| root.join(path).is_file()).collect();
    if own.is_empty() || base == git(root, &["rev-parse", "--verify", &format!("{main}^{{commit}}")])? {
        return Ok(vec![]);
    }
    let theirs = git(root, &["diff", "--name-only", "-z", "--no-renames", &base, main, "--", "*.rs"])?;
    let theirs: Vec<String> = theirs.split('\0').filter(|path| is_scanned(path)).map(str::to_owned).collect();
    let after: Vec<(String, String)> = texts_at(root, main, &theirs)?.into_iter().collect();
    let mut types = grown(&texts_at(root, &base, &theirs)?, &after);
    // The change can add a field of its own to the type.
    for grown in &mut types {
        let src = std::fs::read_to_string(root.join(&grown.path)).unwrap_or_default();
        let own = types_of(&src).remove(&grown.name).flatten().unwrap_or_default();
        grown.known.extend(own.into_iter().map(|(name, _)| name));
    }
    let hunks = moved_code::Hunks::by_file(&line_diff(root, &base)?);
    let before = texts_at(root, &base, &own)?;
    // The main branch has the initializers of the base already. One that loses its `..` counts as new.
    let is_new = |grown: &Grown, path: &str, line: usize| {
        let Some(old) = before.get(path) else { return true };
        let Some(line) = hunks.get(path).map_or(Some(line), |hunks| hunks.base_line(line)) else { return true };
        let lines = Lines::new(old);
        !initializers(&mask(old), &grown.name).iter().any(|(at, _)| lines.of(*at) == line)
    };
    let note = |grown: &Grown| format!("`{}` needs {} on {main} ({})", grown.name, listed(&grown.new), grown.path);
    lacking(root, &types, &read_all(root, &own)?, &note, &is_new)
}

fn listed(fields: &[String]) -> String {
    fields.iter().map(|field| format!("`{field}`")).collect::<Vec<_>>().join(" and ")
}

/// The types with named fields that `src` declares. `None` for a name that it declares twice, and for fields
/// that cannot be read.
fn types_of(src: &str) -> HashMap<String, Option<Fields>> {
    let mut found = HashMap::new();
    if !src.contains("struct") && !src.contains("enum") {
        return found;
    }
    let m = mask(src);
    for (name, open) in declared(&m).into_iter().filter(|&(_, open)| m[open] == b'{') {
        let own = fields(&m, open).map(|fields| fields.into_iter().map(|field| (field.name, field.gated)).collect());
        found.entry(name).and_modify(|seen| *seen = None).or_insert(own);
    }
    found
}

/// The types that get a field between `before` and `after`, the texts of the same files.
fn grown(before: &HashMap<String, String>, after: &[(String, String)]) -> Vec<Grown> {
    let found = parallel::map(after, |(path, src)| {
        let Some(old) = before.get(path).filter(|old| *old != src).map(|old| types_of(old)) else { return vec![] };
        let grew = |(name, now): (String, Option<Fields>)| {
            let (Some(now), Some(Some(old))) = (now, old.get(&name)) else { return None };
            let was_there = |name: &str| old.iter().any(|(old, _)| old == name);
            let needed = || now.iter().filter(|(_, gated)| !gated).map(|(name, _)| name.clone());
            let new: Vec<String> = needed().filter(|name| !was_there(name)).collect();
            let kept: BTreeSet<String> = needed().filter(|name| was_there(name)).collect();
            let known = now.iter().chain(old).map(|(name, _)| name.clone()).collect();
            (!new.is_empty() && (!kept.is_empty() || old.is_empty())).then(|| Grown { name, path: path.clone(), new, kept, known })
        };
        types_of(src).into_iter().filter_map(grew).collect()
    });
    let mut found: Vec<Grown> = found.into_iter().flatten().collect();
    found.sort_by(|a, b| (&a.path, &a.name).cmp(&(&b.path, &b.name)));
    found
}

/// The name that is written right before the `{` of the type `name`.
fn last_name(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

/// The scanned files of the work tree that name one of `types`.
fn naming(root: &Path, types: &[&Grown]) -> Vec<String> {
    let names: Vec<&str> = types.iter().map(|grown| last_name(&grown.name)).collect::<BTreeSet<_>>().into_iter().collect();
    let mut found = BTreeSet::new();
    for names in names.chunks(NAMES) {
        let patterns = names.iter().flat_map(|name| ["-e", *name]);
        let args: Vec<&str> = ["grep", "--untracked", "-z", "-l", "-w", "-F"].into_iter().chain(patterns).chain(["--", "*.rs"]).collect();
        // Git also fails when no file matches.
        let list = git(root, &args).unwrap_or_default();
        found.extend(list.split('\0').filter(|path| is_scanned(path)).map(str::to_owned));
    }
    found.into_iter().collect()
}

/// The hits of `sources` for `types`, each with the text of `note`, that `counts` accepts by the path and the
/// line.
fn lacking(
    root: &Path,
    types: &[Grown],
    sources: &[(String, String)],
    note: &(dyn Fn(&Grown) -> String + Sync),
    counts: &(dyn Fn(&Grown, &str, usize) -> bool + Sync),
) -> Result<Vec<Hit>, String> {
    if types.is_empty() {
        return Ok(vec![]);
    }
    let found = parallel::map(sources, |(path, src)| {
        let named: Vec<usize> = (0..types.len()).filter(|&of| src.contains(last_name(&types[of].name))).collect();
        if named.is_empty() {
            return vec![];
        }
        let m = mask(src);
        let given: Vec<(usize, usize, BTreeSet<String>)> =
            named.into_iter().flat_map(|of| initializers(&m, &types[of].name).into_iter().map(move |(at, given)| (of, at, given))).collect();
        let lacks = |grown: &Grown, given: &BTreeSet<String>| {
            given.is_subset(&grown.known) && given.is_superset(&grown.kept) && grown.new.iter().any(|name| !given.contains(name))
        };
        let given: Vec<_> = given.into_iter().filter(|(of, _, given)| lacks(&types[*of], given)).collect();
        if given.is_empty() {
            return vec![];
        }
        let (file, allows) = (File::new(path, src), allows(src, &m));
        let hit = |(of, at, given): (usize, usize, BTreeSet<String>)| {
            let hit = file.hit(at, Rule::MissingField, file.test_at(at), note(&types[of]));
            (counts(&types[of], path, hit.line) && !is_allowed(&allows, hit.rule, hit.first, hit.line)).then_some(Lacking { of, given, hit })
        };
        given.into_iter().filter_map(hit).collect()
    });
    let found: Vec<Lacking> = found.into_iter().flatten().collect();
    // Another type of the name can have just these fields.
    let of: BTreeSet<usize> = found.iter().map(|lacking| lacking.of).collect();
    let named = naming(root, &of.into_iter().map(|of| &types[of]).collect::<Vec<_>>());
    let others: Vec<(String, HashMap<String, Option<Fields>>)> = parallel::map(&read_all(root, &named)?, |(path, src)| (path.clone(), types_of(src)));
    let fits = |lacking: &Lacking| {
        let Grown { name, path, .. } = &types[lacking.of];
        others.iter().filter(|(own, _)| own != path).filter_map(|(_, types)| types.get(name)).any(|fields| {
            fields.as_ref().is_none_or(|fields| {
                fields.iter().all(|(name, gated)| *gated || lacking.given.contains(name))
                    && lacking.given.iter().all(|given| fields.iter().any(|(name, _)| name == given))
            })
        })
    };
    Ok(found.into_iter().filter(|lacking| !fits(lacking)).map(|lacking| lacking.hit).collect())
}

/// The path of `imports` that brings in `name`.
fn import_of<'i>(imports: &'i [(usize, String)], name: &str) -> Option<&'i str> {
    imports.iter().map(|(_, path)| path.as_str()).find(|import| import.strip_suffix(name).is_some_and(|path| path.ends_with("::")))
}

/// Whether `path` leads to a crate outside the workspace. `imports` are the paths that the file imports, and
/// `is_import` whether `path` is one of them.
fn is_foreign(m: &[u8], imports: &[(usize, String)], path: &str, is_import: bool) -> bool {
    let first = path.trim_start_matches("::").split("::").next().unwrap_or_default();
    let is_module = || words(m, b"mod", 0, m.len()).into_iter().any(|at| m[skip_ws(m, at + "mod".len())..].starts_with(first.as_bytes()));
    if matches!(first, "crate" | "self" | "super" | "Self") || first.starts_with("vectorcraft") || is_module() {
        return false;
    }
    match import_of(imports, first).filter(|_| !is_import) {
        // `use other::shapes;` and `shapes::Shape { … }`
        Some(import) => is_foreign(m, imports, import, true),
        // A `*` can bring in the module.
        None => is_import || !imports.iter().any(|(_, import)| import.ends_with("::*")),
    }
}

/// The names of a type in a file: its own, and the ones of [`aliases`].
struct Names<'a> {
    name: &'a str,
    others: Vec<(String, Range<usize>)>,
}

impl Names<'_> {
    /// Whether `path` is the type. Its own name can have modules before it, and another name has none.
    fn has(&self, path: &str, at: usize) -> bool {
        last_name(path) == self.name || self.others.iter().any(|(other, scope)| other == path && scope.contains(&at))
    }
}

/// The other names that `m` gives the type `name` of the workspace: `S` for `use shape::Shape as S;` and for
/// `type S = Shape;`. A name that also stands for another type somewhere in the file is left out.
fn aliases(m: &[u8], imports: &[(usize, String)], name: &str) -> Vec<(String, Range<usize>)> {
    let mut found = vec![];
    let mut declared: Vec<String> = declared(m).into_iter().map(|(name, _)| name).collect();
    for (at, import) in imports {
        // The imports are written without spaces.
        let renamed = last_name(import).strip_prefix(name).and_then(|rest| rest.strip_prefix("as"));
        let Some(alias) = renamed.filter(|alias| !matches!(*alias, "" | "_")) else { continue };
        // `use Shape as S;` names the type that the file already has.
        let path = import.rsplit_once("::").map(|(path, _)| path);
        if path.is_none_or(|path| !is_foreign(m, imports, &format!("{path}::{name}"), true)) {
            found.push((alias.to_owned(), *at));
        }
    }
    for at in words(m, b"type", 0, m.len()) {
        let from = skip_ws(m, at + "type".len());
        let to = from + name_len(m, from);
        let mut equals = skip_ws(m, to);
        if m.get(equals) == Some(&b'<') {
            equals = skip_ws(m, angle_end(m, equals));
        }
        // The `type` of a trait or an `impl` is named after `Self::`.
        if m.get(equals) != Some(&b'=') || type_head(m, at).is_some() {
            continue;
        }
        let alias = String::from_utf8_lossy(&m[from..to]).into_owned();
        declared.push(alias.clone());
        let ty = norm(&m[equals + 1..statement_end(m, equals)]);
        let path = ty.split('<').next().unwrap_or_default();
        if last_name(path) == name && (path == name || !is_foreign(m, imports, path, false)) {
            found.push((alias, at));
        }
    }
    let is_import = |import: &str, alias: &str| last_name(import).strip_suffix(alias).is_some_and(|rest| rest.is_empty() || rest.ends_with("as"));
    let given = |alias: &str| {
        imports.iter().filter(|(_, import)| is_import(import, alias)).count() + declared.iter().filter(|own| own.as_str() == alias).count()
    };
    let is_only = |alias: &str| found.iter().filter(|(own, _)| own.as_str() == alias).count() == given(alias);
    let scoped = |(alias, at): &(String, usize)| {
        let scope = enclosing_brace(m, *at).map_or(Some(0..m.len()), |open| matching(m, open).map(|close| open + 1..close));
        scope.map(|scope| (alias.clone(), scope))
    };
    found.iter().filter(|(alias, _)| is_only(alias)).filter_map(scoped).collect()
}

/// Whether an import of `m` gives the name to another type (`use other::Size as Shape;`).
fn is_given_away(m: &[u8], name: &str) -> bool {
    let is_name = |at: usize| &m[at..at + name_len(m, at)] == name.as_bytes();
    let renames = |at: usize| words(m, b"as", at, statement_end(m, at)).into_iter().any(|at| is_name(skip_ws(m, at + "as".len())));
    words(m, b"use", 0, m.len()).into_iter().any(renames)
}

/// Each `name { … }` of `m` that writes all its fields: where its name is, and the fields.
fn initializers(m: &[u8], name: &str) -> Vec<(usize, BTreeSet<String>)> {
    let (last, of_enum) = (last_name(name), name.split_once("::").map(|(of_enum, _)| of_enum));
    let (imports, of_file) = (imports_at(m).collect::<Vec<_>>(), of_enum.unwrap_or(last));
    if is_given_away(m, of_file) || import_of(&imports, of_file).is_some_and(|import| is_foreign(m, &imports, import, true)) {
        return vec![];
    }
    let names = &Names { name: of_file, others: aliases(m, &imports, of_file) };
    // `other::Shape { … }`
    let is_elsewhere = |at: usize| {
        let path = String::from_utf8_lossy(&m[path_start(m, at)..at]).into_owned();
        if path.is_empty() {
            return false;
        }
        let owner = path.trim_end_matches("::");
        let written = if of_enum.is_some() { last_name(owner).as_bytes() } else { &m[at..at + name_len(m, at)] };
        // Another name of the type has no path before it.
        if names.others.iter().any(|(other, _)| other.as_bytes() == written) {
            return of_enum.is_none() || owner.as_bytes() != written;
        }
        !path.starts_with(&format!("{of_file}::")) && is_foreign(m, &imports, &path, false)
    };
    // `Sized { w: f64 }` in an enum declares a variant.
    let declarations: Vec<usize> = declared(m).into_iter().map(|(_, open)| open).collect();
    let mut found = vec![];
    let mut written_as = BTreeSet::new();
    let own = if of_enum.is_none() { words(m, b"Self", 0, m.len()) } else { vec![] };
    let own = own.into_iter().filter(|&at| self_type(m, at, names));
    if of_enum.is_none() {
        written_as.extend(names.others.iter().map(|(alias, _)| alias.as_str()).filter(|alias| *alias != last));
    }
    let named = std::iter::once(last)
        .chain(written_as)
        .flat_map(|name| words(m, name.as_bytes(), 0, m.len()).into_iter().filter(move |&at| name == last || names.has(name, at)));
    for at in named.chain(own) {
        let mut open = skip_ws(m, at + name_len(m, at));
        if m[open..].starts_with(b"::") {
            open = skip_ws(m, open + 2);
            if m.get(open) == Some(&b'<') {
                open = skip_ws(m, angle_end(m, open));
            }
        }
        if m.get(open) != Some(&b'{') || declarations.contains(&open) || !is_value(m, at, of_enum.map(|_| names)) || is_elsewhere(at) {
            continue;
        }
        found.extend(written(m, open).map(|given| (at, given)));
    }
    found
}

/// Whether the head that gives meaning to `Self` at `at` names the type.
fn self_type(m: &[u8], mut at: usize, names: &Names) -> bool {
    loop {
        if let Some((from, open)) = type_head(m, at) {
            return names.has(&type_path(m, (from, open)), open);
        }
        let Some(open) = enclosing_open(m, at) else { return false };
        at = open;
    }
}

/// Whether the name at `at`, with a `{` after it, is a value or a pattern of a struct, or of a variant of
/// the enum with the names `of_enum`. It can also be a declaration, the type of an `impl`, or the result of a
/// function before its body.
fn is_value(m: &[u8], at: usize, of_enum: Option<&Names>) -> bool {
    let mut head = m[..at].trim_ascii_end();
    let mut parent: Option<&[u8]> = None;
    while let Some(path) = head.strip_suffix(b"::") {
        let path = path.trim_ascii_end();
        let from = path.iter().rposition(|&c| !is_ident(c)).map_or(0, |end| end + 1);
        parent = parent.or(Some(&path[from..]));
        head = path[..from].trim_ascii_end();
    }
    let is_type = |name: &[u8]| name.first().is_some_and(u8::is_ascii_uppercase);
    match of_enum {
        Some(of_enum) => {
            let is_named = parent.is_some_and(|parent| of_enum.has(&String::from_utf8_lossy(parent), at));
            let is_self = || parent.is_some_and(|parent| parent == b"Self") && self_type(m, at, of_enum);
            if !is_named && !is_self() {
                return false;
            }
        }
        // `Kind::Shape { … }` is a variant.
        None if parent.is_some_and(is_type) => return false,
        None => {}
    }
    // `-> &'a mut Shape {`
    loop {
        let from = head.iter().rposition(|&c| !is_ident(c)).map_or(0, |end| end + 1);
        let before = head[..from].trim_ascii_end();
        head = match &head[from..] {
            b"mut" => before,
            _ if head[..from].ends_with(b"'") => head[..from - 1].trim_ascii_end(),
            b"struct" | b"enum" | b"union" | b"impl" | b"for" | b"trait" | b"mod" | b"dyn" | b"as" => return false,
            b"" if head.ends_with(b"&") => head[..head.len() - 1].trim_ascii_end(),
            // `impl<T> Shape {` and `-> Shape {`, and not the `=>` of an arm.
            _ => return !head.ends_with(b">") || head.ends_with(b"=>"),
        };
    }
}

/// The fields between the `{` at `open` and its `}`. `None` with a `..`, and for a part that is no field.
fn written(m: &[u8], open: usize) -> Option<BTreeSet<String>> {
    let close = matching(m, open)?;
    let field = |(from, to): (usize, usize)| {
        let mut at = after_attributes(m, from, to);
        loop {
            let name = &m[at..at + name_len(m, at)];
            // `Shape { ref mut w, h }`
            if !matches!(name, b"ref" | b"mut") {
                return (!name.is_empty()).then(|| String::from_utf8_lossy(name).into_owned());
            }
            at = skip_ws(m, at + name.len());
        }
    };
    split_args(m, open + 1, close).into_iter().filter(|&(from, to)| !m[from..to].trim_ascii().is_empty()).map(field).collect()
}

#[cfg(test)]
mod tests {
    use super::super::finish;
    use super::*;

    const SHAPE: &str = "crates/a/src/shape.rs";
    const USES: &str = "crates/b/src/tests.rs";
    const OLD: &str = "pub struct Shape<T> {\n    pub w: f64,\n    h: T,\n}\npub enum Kind {\n    Sized { w: f64 },\n    Other,\n}\n";

    /// A repository with a commit of its files.
    struct Repo(tempfile::TempDir);

    impl Repo {
        fn new(files: &[(&str, &str)]) -> Repo {
            let repo = Repo(tempfile::Builder::new().prefix("test-lint-field-").tempdir().unwrap());
            repo.git(&["init", "--quiet"]);
            repo.commit(files);
            repo
        }

        fn git(&self, args: &[&str]) -> String {
            let set = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"];
            git(self.0.path(), &[&set[..], args].concat()).unwrap()
        }

        fn write(&self, files: &[(&str, &str)]) {
            for (path, src) in files {
                let path = self.0.path().join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, src).unwrap();
            }
        }

        fn commit(&self, files: &[(&str, &str)]) {
            self.write(files);
            self.git(&["add", "-A"]);
            self.git(&["commit", "--quiet", "-m", "files"]);
        }
    }

    fn places(hits: &[Hit]) -> Vec<(&str, usize)> {
        hits.iter().map(|h| (h.path.as_str(), h.line)).collect()
    }

    #[test]
    fn a_type_that_gets_a_field_is_found() {
        let new = OLD.replace("    h: T,", "    h: T,\n    pub r: u8,\n    #[cfg(windows)]\n    d: u8,").replace("w: f64 }", "w: f64, h: f64 }");
        let before = HashMap::from([(SHAPE.to_owned(), OLD.to_owned())]);
        let after = |src: &str| [(SHAPE.to_owned(), src.to_owned())];
        let set = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<BTreeSet<_>>();
        let made = |name: &str, new: &str, kept: &[&str], known: &[&str]| Grown {
            name: name.to_owned(),
            path: SHAPE.to_owned(),
            new: vec![new.to_owned()],
            kept: set(kept),
            known: set(known),
        };
        assert_eq!(
            grown(&before, &after(&new)),
            [made("Kind::Sized", "h", &["w"], &["h", "w"]), made("Shape", "r", &["h", "w"], &["d", "h", "r", "w"])]
        );
        assert_eq!(grown(&before, &after(&OLD.replace("    h: T,\n", ""))), [], "a field less");
        assert_eq!(
            grown(&before, &after(&format!("{new}mod other {{\n    struct Shape {{ a: u8 }}\n    enum Kind {{ Sized {{ a: u8 }} }}\n}}\n"))),
            []
        );
        assert_eq!(grown(&HashMap::new(), &after(&new)), [], "a new file");
        let empty = HashMap::from([(SHAPE.to_owned(), "struct Shape {}\n".to_owned())]);
        assert_eq!(grown(&empty, &after("struct Shape {\n    r: u8,\n}\n")), [made("Shape", "r", &[], &["r"])], "its first field");
    }

    #[test]
    fn the_initializers_and_the_patterns_of_a_type_are_read() {
        let fields = |src: &str, name: &str| {
            let found = initializers(&mask(src), name);
            found.into_iter().map(|(_, given)| given.into_iter().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>()
        };
        for src in [
            "let a = Shape { w: 1.0, h };",
            "use crate::a; call(&a::Shape::<u8> { w: f(1, 2), #[cfg(test)] h: 2 });",
            "let Shape { ref w, h: mut b } = a;",
            "match a { 1 => Shape { w, h: { 3 }, }, }",
            "Pair { a: Shape { w, h } }",
            "mod other; use other::Shape; let a = Shape { w, h };",
            "use vectorcraft_doc::Shape; let a = Shape { w, h };",
            "impl<T> Default for Shape<T> { fn default() -> Self { f(Self { w, h }) } }",
            "impl Other { fn f() -> Self { Self { w } } }\nimpl a::Shape { fn f() -> Self { Self { w, h } } }",
        ] {
            assert_eq!(fields(src, "Shape"), ["h w"], "{src}");
        }
        for src in [
            "let a = Shape { w, ..b };",
            "let Shape { w, .. } = a;",
            "struct Shape { w: f64, h: f64 }",
            "impl Shape { }",
            "impl<T> Draw for Shape { }",
            "impl<T> Shape { }",
            "fn f<'a>() -> &'a mut Shape { w }",
            "fn f() -> a::Shape { w }",
            "Kind::Shape { w, h }",
            "Shape { $w, h }",
            "OtherShape { w, h }",
            "enum Kind { Shape { w: f64, h: f64 } }",
            "use other::{a::Shape, b}; let a = Shape { w, h };",
            "use other::a; let a = a::Shape { w, h };",
            "let a = other::Shape { w, h };",
        ] {
            assert_eq!(fields(src, "Shape"), Vec::<String>::new(), "{src}");
        }
        assert_eq!(fields("a(Kind::Sized { w }, Other::Sized { h }, Sized { h }, crate::Kind::Sized { d })", "Kind::Sized"), ["w", "d"]);
        assert_eq!(fields("impl Kind { fn f() { Self::Sized { w } } }\nimpl Other { fn f() { Self::Sized { h } } }", "Kind::Sized"), ["w"]);
        // Under another name.
        for src in [
            "use crate::shape::Shape as S; let a = S { w, h };",
            "use vectorcraft_doc::{Kind, Shape as S}; let a = S::<u8> { w, h };",
            "use crate::shape::Shape as S; impl S { fn f() -> Self { Self { w, h } } }",
            "mod a { use crate::Shape as S; impl S { fn f() -> Self { Self { w, h } } } }",
            "#[cfg(unix)] use crate::a::Shape as S; #[cfg(windows)] use crate::b::Shape as S; let a = S { w, h };",
            "use crate::shape::Shape; use Shape as S; let a = S { w, h };",
            "use Shape as S; let a = S { w, h };",
            "type S = Shape; let a = S { w, h };",
            "type S<T> = crate::shape::Shape<T>; let a = S { w, h };",
        ] {
            assert_eq!(fields(src, "Shape"), ["h w"], "{src}");
        }
        for src in [
            "use other::Shape as S; let a = S { w, h };",
            "use other::Shape; use Shape as S; let a = S { w, h };",
            "use std::ops::Range as Shape; use Shape as S; let a = S { w, h };",
            "use crate::{b, size::Size as Shape}; let a = Shape { w, h };",
            "use crate::shape::Shape as _; let a = S { w, h };",
            "use crate::shape::Shapes as S; let a = S { w, h };",
            "type S = other::Shape; let a = S { w, h };",
            "type S = Vec<Shape>; let a = S { w, h };",
            "mod a { use crate::Shape as S; }\nmod b { use crate::other::*; fn f() { S { w, h } } }",
            "mod a { type S = Shape; }\nmod b { impl S { fn f() { Self { w, h } } } }",
            "fn a() { use crate::Shape as S; S { w, h } }\nfn b() { use crate::Size as S; S { w, h } }",
            "fn a() { type S = Shape; }\nfn b() { use crate::S; S { w, h } }",
            "fn a() { type S = Shape; }\nfn b() { struct S { w: u8, h: u8 } S { w, h } }",
            "use crate::shape::Shape as S; let a = crate::other::S { w, h };",
            "use crate::shape::Shape as S; impl crate::other::S { fn f() -> Self { Self { w, h } } }",
            "impl Draw for A { type S = Shape; }\nfn f() { S { w, h } }",
        ] {
            assert_eq!(fields(src, "Shape"), Vec::<String>::new(), "{src}");
        }
        let twice = "mod a { use crate::Shape as S; fn f() { S { w } } }\nmod b { type S = Shape; fn f() { S { h } } }";
        assert_eq!(fields(twice, "Shape"), ["w", "h"]);
        assert_eq!(fields("use crate::Kind as K; a(K::Sized { w }, S::Sized { h }, crate::other::K::Sized { d })", "Kind::Sized"), ["w"]);
        let variant = "mod a { use crate::Kind as K; fn f() { K::Sized { w } } }\nmod b { fn f() { K::Sized { h } } }";
        assert_eq!(fields(variant, "Kind::Sized"), ["w"]);
    }

    #[test]
    fn an_initializer_of_an_unchanged_file_is_reported() {
        let uses =
            "fn a() {\n    let a = Shape { w: 1.0, h: 2.0 };\n    let b = Shape { w: 1.0, h: 2.0, r: 3 };\n    let c = Kind::Sized { w: 1.0 };\n}\n";
        let repo = Repo::new(&[(SHAPE, OLD), (USES, uses)]);
        let found = || added(repo.0.path(), "HEAD").unwrap();
        assert_eq!(places(&found()), []);
        repo.write(&[(SHAPE, &OLD.replace("    h: T,", "    h: T,\n    r: u8,"))]);
        let hits = found();
        assert_eq!(places(&hits), [(USES, 2)]);
        assert_eq!(hits[0].note, "`Shape` needs `r` (crates/a/src/shape.rs)");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("missing-field: write the field"), "{failed}");
        repo.write(&[(USES, &uses.replace("    let a", "    // test-lint: allow missing-field a macro adds it\n    let a"))]);
        assert_eq!(places(&found()), []);
        // The crate has a `Shape` of its own.
        repo.write(&[(USES, uses), ("crates/b/src/lib.rs", "struct Shape {\n    w: f64,\n    h: f64,\n}\n")]);
        assert_eq!(places(&found()), []);
    }

    #[test]
    fn the_main_branch_of_upstream_comes_first() {
        let repo = Repo::new(&[(SHAPE, OLD)]);
        let root = repo.0.path();
        repo.git(&["branch", "work"]);
        repo.commit(&[(SHAPE, &OLD.replace("    h: T,", "    h: T,\n    r: u8,"))]);
        let theirs = repo.git(&["rev-parse", "HEAD"]);
        repo.git(&["checkout", "--quiet", "work"]);
        repo.write(&[(USES, "fn a() {\n    let a = Shape { w: 1.0, h: 2.0 };\n}\n")]);
        let notes = |is_merged| since_in(root, "HEAD", is_merged).unwrap().into_iter().map(|hit| hit.note).collect::<Vec<_>>();
        assert_eq!(main_branch(root), None);
        assert_eq!(notes(false), Vec::<String>::new());
        repo.git(&["update-ref", "refs/remotes/origin/main", theirs.trim()]);
        assert_eq!(main_branch(root), Some("origin/main"));
        assert_eq!(notes(false), ["`Shape` needs `r` on origin/main (crates/a/src/shape.rs)"]);
        assert_eq!(notes(true), Vec::<String>::new(), "GitHub Actions checks out a tree that has it merged");
        // A branch without a common commit is left out.
        let apart = repo.git(&["commit-tree", "-m", "apart", "HEAD^{tree}"]);
        repo.git(&["update-ref", "refs/remotes/upstream/main", apart.trim()]);
        assert_eq!(main_branch(root), Some("origin/main"));
        repo.git(&["update-ref", "refs/remotes/upstream/main", "HEAD"]);
        assert_eq!(main_branch(root), Some("upstream/main"));
        assert_eq!(notes(false), Vec::<String>::new(), "that branch has no field more");
    }

    #[test]
    fn a_new_initializer_without_a_field_of_the_main_branch_is_reported() {
        let old = "fn a() {\n    let a = Shape { w: 1.0, h: 2.0 };\n}\n";
        const WIDE: &str = "crates/b/src/wide.rs";
        let wide = "fn a() {\n    let a = Shape {\n        w: 1.0,\n        h: 2.0,\n    };\n    let b = Shape {\n        w: 1.0,\n        h: 2.0,\n        ..a\n    };\n}\n";
        let repo = Repo::new(&[(SHAPE, OLD), (USES, old), (WIDE, wide)]);
        repo.git(&["branch", "work"]);
        repo.commit(&[(SHAPE, &OLD.replace("    h: T,", "    h: T,\n    r: u8,")), (USES, "")]);
        repo.git(&["branch", "theirs"]);
        repo.git(&["checkout", "--quiet", "work"]);
        let found = || on_main(repo.0.path(), "theirs").unwrap();
        assert_eq!(places(&found()), []);
        repo.write(&[(USES, &format!("{old}{}", old.replace("fn a", "fn b"))), ("crates/b/src/new.rs", old)]);
        let hits = found();
        assert_eq!(places(&hits), [("crates/b/src/new.rs", 2), (USES, 5)], "the older initializer is on the main branch too");
        assert_eq!(hits[0].note, "`Shape` needs `r` on theirs (crates/a/src/shape.rs)");
        // The change adds a field too.
        repo.write(&[(SHAPE, &OLD.replace("    h: T,", "    h: T,\n    c: u8,")), (USES, &old.replace("h: 2.0", "h: 2.0, c: 1"))]);
        assert_eq!(places(&found()), [("crates/b/src/new.rs", 2), (USES, 2)]);
        repo.write(&[(SHAPE, OLD), (WIDE, &wide.replacen("w: 1.0", "w: 3.0", 1).replace("        ..a\n", "")), (USES, old)]);
        std::fs::remove_file(repo.0.path().join("crates/b/src/new.rs")).unwrap();
        assert_eq!(places(&found()), [(WIDE, 6)], "one gets another value, and one loses its `..`");
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "--quiet", "-m", "work"]);
        repo.git(&["merge", "--quiet", "--no-edit", "-X", "ours", "theirs"]);
        assert_eq!(places(&found()), [], "the merged tree is checked against its own declarations");
    }
}
