//! The `cut-title` rule: the title of a document cut at its last dot.
//!
//! A title can have dots of its own: without what follows the last one, `project.v2` is `project`.
//! `DocState::title_file_stem` takes the extension off a title that is the name of the document's file, and from
//! another title only a file extension the app knows. `DocState::save_stem` gives the stem of the document's file and,
//! without a file, what `title_file_stem` gives.
//!
//! The rule reads the code that ships. It reports `file_stem(…)` and `Path::new(…).file_stem()` of a title, and
//! `rsplit_once`, `rsplitn`, `rsplit` and `rfind` that look for a `.` in one. A title is a local, a field or a method
//! named `title`. The rule follows it through up to four locals of other names.

use super::flow::{Callable, Source, Span, arguments, bare, callables, path_start, receiver, source, whole_call};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, name_byte, norm};

/// The methods that find the last dot of a text.
const CUTS: [&str; 4] = ["rsplit_once", "rsplitn", "rsplit", "rfind"];

/// The methods that give the text they are called on.
const SAME_TEXT: [&str; 6] = [".as_str()", ".as_ref()", ".clone()", ".to_string()", ".to_owned()", ".trim()"];

/// How many locals a title is followed through.
const STEPS: usize = 4;

/// The titles that the code of `file` that ships cuts at their last dot. `module_cfgs` are the predicates that its
/// module inherits.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let cuts = ["file_stem", "rsplit", "rfind"].iter().any(|cut| contains(file.src, cut.as_bytes()));
    if !cuts || !contains(file.src, b"title") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let all = callables(&m);
    let cuts_title = |at: usize, name: &str, method: bool| {
        let text = match (name, method) {
            ("file_stem", false) => arguments(&m, at).first().map(|&arg| path_text(&m, &all, arg).unwrap_or(arg)),
            ("file_stem", true) => path_text(&m, &all, receiver(&m, at)),
            (_, true) if CUTS.contains(&name) => arguments(&m, at).last().filter(|what| is_dot(&file.src_norm(**what))).map(|_| receiver(&m, at)),
            _ => None,
        };
        text.is_some_and(|text| is_title(&m, &all, text))
    };
    let found = calls_at(&m, 0, m.len()).into_iter().filter(|(at, name, method)| cuts_title(*at, name, *method));
    found.map(|(at, ..)| file.hit(at, Rule::CutTitle, "", "a title such as `project.v2` loses its last part".to_owned())).collect()
}

/// Whether `what` is the literal of a dot: `'.'`, `"."` or the raw `r"."`.
fn is_dot(what: &str) -> bool {
    what == "'.'" || what.trim_start_matches('r').trim_matches('#') == "\".\""
}

/// The text that the path is made from: `title` for `Path::new(&title)`.
fn path_text(m: &[u8], all: &[Callable], path: Span) -> Option<Span> {
    let (at, name) = whole_call(m, value(m, all, path))?;
    let owner = norm(&m[path_start(m, at)..at]);
    let made = (name == "new" && owner.ends_with("Path::")) || (name == "from" && owner.ends_with("PathBuf::"));
    arguments(m, at).first().copied().filter(|_| made)
}

/// Whether the expression is a title, as it is written or as the local that it is got it.
fn is_title(m: &[u8], all: &[Callable], text: Span) -> bool {
    [text, value(m, all, text)].into_iter().any(|(from, to)| {
        let written = norm(&m[from..to]);
        let name = same_text(&written);
        let name = name.strip_suffix("()").unwrap_or(name);
        name.rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).next() == Some("title")
    })
}

/// The expression, or the one that the local it is gets, also where the local is written with calls that give the
/// same text.
fn value(m: &[u8], all: &[Callable], text: Span) -> Span {
    let mut text = bare(m, text);
    for _ in 0..STEPS {
        let written = norm(&m[text.0..text.1]);
        let name = same_text(&written);
        if name.is_empty() || !name.bytes().all(name_byte) {
            break;
        }
        let Some(Source::Let(given)) = source(m, all, name, text.0) else { break };
        text = bare(m, given);
    }
    text
}

/// `written` without the calls of [`SAME_TEXT`] at its end.
fn same_text(written: &str) -> &str {
    let mut text = written;
    while let Some(same) = SAME_TEXT.iter().find_map(|end| text.strip_suffix(end)) {
        text = same;
    }
    text
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::Hit;

    const EXPORT: &str = "crates/x/src/export.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "cut-title").collect()
    }

    fn named(body: &str) -> String {
        format!("fn stem(st: &DocState, doc: &Document, title: &str) -> String {{\n    {body}\n}}\n")
    }

    #[test]
    fn a_title_cut_at_its_last_dot_is_reported() {
        for body in [
            "doc.title.rsplit_once('.').map_or(doc.title.as_str(), |(stem, _)| stem).to_string()",
            "title.rsplitn(2, '.').last().unwrap_or_default().to_string()",
            "title.rsplit(\".\").last().unwrap_or_default().to_string()",
            "title.rsplit_once(r\".\").map_or(title, |(stem, _)| stem).to_string()",
            "title.rsplit_once(r#\".\"#).map_or(title, |(stem, _)| stem).to_string()",
            "title[..title.rfind('.').unwrap_or(title.len())].to_string()",
            "file_stem(title)",
            "fileio::file_stem(&doc.title)",
            "super::file_stem(&st.title())",
            "let name = doc.title.clone();\n    fileio::file_stem(&name)",
            "let résumé = doc.title.clone();\n    fileio::file_stem(&résumé)",
            "let name = doc.title.clone();\n    name.as_str().rsplit_once('.').map_or(title, |(stem, _)| stem).to_string()",
            "std::path::Path::new(title).file_stem().unwrap_or_default().to_string_lossy().into_owned()",
            "Path::file_stem(Path::new(title)).unwrap_or_default().to_string_lossy().into_owned()",
            "let path = PathBuf::from(&doc.title);\n    path\n        .file_stem()\n        .unwrap_or_default()\n        .to_string_lossy()\n        .into_owned()",
        ] {
            assert_eq!(hits_in(EXPORT, &named(body)).len(), 1, "{body}");
        }
    }

    #[test]
    fn a_title_is_followed_through_up_to_four_locals() {
        let four = "let first = title;\n    let second = first;\n    let third = second;\n    let fourth = third;";
        assert_eq!(hits_in(EXPORT, &named(&format!("{four}\n    file_stem(fourth)"))).len(), 1);
        assert_eq!(hits_in(EXPORT, &named(&format!("{four}\n    let fifth = fourth;\n    file_stem(fifth)"))), []);
    }

    #[test]
    fn other_names_and_other_cuts_are_not_reported() {
        for body in [
            "st.title_file_stem()",
            "fileio::title_file_stem(&doc.title, false)",
            "fileio::file_stem(path)",
            "fileio::file_stem(&doc.title_path)",
            "title.rsplit_once(' ').map_or(title, |(stem, _)| stem).to_string()",
            "title.split_once('.').map_or(title, |(stem, _)| stem).to_string()",
            "let name = file_name(title);\n    fileio::file_stem(&name)",
            "Path::new(title).extension().unwrap_or_default().to_string_lossy().into_owned()",
            "// fileio::file_stem(title)\n    title.to_string()",
        ] {
            assert_eq!(hits_in(EXPORT, &named(body)), [], "{body}");
        }
        assert_eq!(hits_in(EXPORT, "fn file_stem(title: &str) -> String {\n    title.to_string()\n}\n"), []);
        let src = named("file_stem(title)");
        assert_eq!(hits_in("crates/x/src/tests.rs", &src), []);
        assert_eq!(hits_in(EXPORT, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn the_hit_names_the_helper_and_takes_a_reason() {
        let src = named("file_stem(title)");
        let failed = finish(&hits_in(EXPORT, &src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("cut-title") && failed.contains("title_file_stem"), "{failed}");
        let allowed = src.replace("    file_stem", "    // test-lint: allow cut-title the title is a file name here\n    file_stem");
        assert_ne!(allowed, src);
        assert_eq!(hits_in(EXPORT, &allowed), []);
    }
}
