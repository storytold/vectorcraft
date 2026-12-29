//! The `section-name` rule: a panel test that asks for a collapsible section by its title alone.
//!
//! An open `Section` has two nodes of its title: the region of the whole section, and the button of
//! its header. `panel.rect("Font metadata")` gives the region, whose middle is in the body, and
//! `panel.focus("Font metadata")` asks the region for the focus, which it does not take. Ask for the
//! header by its role: `panel.rect_role("Font metadata", Role::BUTTON)`.
//!
//! The rule takes the titles from the calls of `Section::new` in the module of the test and in the
//! modules around it. A title can come through the parameter of a function there
//! (`section(ui, tr("Font metadata"), …)`), also from a module inside that calls the function. A
//! `Section::fixed` has no button and is left out.
//!
//! A closed section has the button only, so a click on the title that opens it is right. A click is
//! reported when the section is open: it starts so without `initially_open`, `open` and `remember`,
//! or the test clicked the title in the same panel before. Not reported: a title that the test keeps
//! in a local, and one that a function of an unrelated file draws.

use std::collections::HashMap;

use super::flow::{Callable, Source, Span, arguments, callables, calls_of, locals, path_start, receiver, source};
use super::{
    File, Hit, INTERFACE_CRATE, INTERFACE_TEST_CRATES, Rule, calls_at, contains, enclosing_open, is_assignment, is_ident, literals_in, mask,
    matching, norm, shadow_binding, skip_ws, words,
};

/// The titles of collapsible sections, with whether the section starts open. `None` when the code does
/// not say.
type Sections = HashMap<String, Option<bool>>;

/// The sections that each module draws, by the path of its file without `.rs` ([`module`]).
pub(super) type Titles = HashMap<String, Sections>;

/// Methods of the panel fixture that find a control by its name alone, whatever its role.
const BY_NAME: &[&str] = &["rect", "focus", "focused", "hover", "press"];

/// Methods of the panel fixture that leave a section as it is, except for a click on its title.
const READS: &[&str] = &[
    "click",
    "click_role",
    "count_named",
    "focused",
    "focused_role",
    "frame",
    "painted",
    "rect",
    "rect_role",
    "shows",
    "shows_role",
    "shows_value",
    "texts",
    "value",
    "value_role",
];

/// A parameter that a function gives to `Section::new`: the function's name, the index, and whether the
/// section starts open.
type Passed = (String, usize, Option<bool>);

pub(super) fn hits(file: &File, titles: &Titles) -> Vec<Hit> {
    // A test of the interface's test crates drives the panel at the same path of the interface.
    let module = match file.path.strip_prefix(INTERFACE_TEST_CRATES).and_then(|rest| rest.split_once('/')) {
        Some((_, rest)) => format!("{INTERFACE_CRATE}/{}", module(rest)),
        None => module(file.path).to_owned(),
    };
    let mut own = Sections::new();
    for (title, open) in titles.iter().filter(|(other, _)| around(other, &module)).flat_map(|(_, own)| own) {
        add(&mut own, title.clone(), *open);
    }
    if own.is_empty() {
        return vec![];
    }
    let m = &file.exec;
    let mut hits = vec![];
    for t in &file.tests {
        // The clicks on each title of a panel: where, and whether on the header.
        let mut clicks: HashMap<_, Vec<(usize, bool)>> = HashMap::new();
        for (at, name, method) in calls_at(m, t.open, t.close) {
            let (click, header) = (name == "click", name == "click_role");
            if !method || !(click || header || BY_NAME.contains(&name.as_str())) {
                continue;
            }
            let args = arguments(m, at);
            let Some(title) = args.first().and_then(|&arg| whole_literal(file.src, m, arg)) else { continue };
            let Some(&starts) = own.get(&title) else { continue };
            // Another panel, or a new one of the same name, has sections of its own.
            let (from, to) = receiver(m, at);
            let panel = String::from_utf8_lossy(&m[from..to]).into_owned();
            let name_end = panel.bytes().take_while(|&c| is_ident(c)).count();
            let (start, local) = (t.open + 1, panel[..name_end].to_owned());
            let made = shadow_binding(&m[start..t.close], &local, at - start);
            let given = words(m, local.as_bytes(), start, at).into_iter().rfind(|word| is_assignment(m, skip_ws(m, word + name_end)));
            if click || header {
                let before = clicks.entry((panel, made, given, title.clone())).or_default();
                let open = is_open(m, &local, starts, before, at);
                before.push((at, header));
                if header || open != Some(true) {
                    continue;
                }
            }
            let mut hit = file.hit(at, Rule::SectionName, &t.name, format!("`{name}(\"{title}\")` finds the region of the section, not its header"));
            hit.last = args.first().map_or(hit.last, |arg| file.lines.of(arg.1));
            hits.push(hit);
        }
    }
    hits
}

/// Whether a section that starts as `starts` is open at `at`, after the `clicks` before it. A click on
/// the header turns it, and a click on its title opens it when it is closed. It can be either after a
/// click in a block that does not hold `at`, such as another branch, and after the test did something
/// else to the `panel` than to click there and to read it (`panel.app().ui.advanced = false`).
fn is_open(m: &[u8], panel: &str, starts: Option<bool>, clicks: &[(usize, bool)], at: usize) -> Option<bool> {
    let reads = |word: usize| {
        let mut end = skip_ws(m, word + panel.len());
        while m[end] == b'[' {
            end = matching(m, end).map_or(at, |close| skip_ws(m, close + 1));
        }
        let from = skip_ws(m, end + 1);
        let to = from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
        m[end] == b'.' && READS.iter().any(|read| read.as_bytes() == &m[from..to])
    };
    let changed = |&(click, _): &(usize, bool)| !words(m, panel.as_bytes(), click, at).into_iter().all(reads);
    // Before the first click the panel is as the test made it.
    if clicks.first().is_some_and(changed) {
        return None;
    }
    clicks.iter().fold(starts, |open, &(click, header)| {
        let mut block = enclosing_open(m, click);
        while let Some(around) = block.filter(|&around| m[around] != b'{') {
            block = enclosing_open(m, around);
        }
        let ran = block.and_then(|block| matching(m, block)).is_none_or(|close| at < close);
        if !ran {
            None
        } else if header {
            open.map(|open| !open)
        } else {
            Some(true)
        }
    })
}

/// Adds a section. Two of one title that start differently are not told apart.
fn add(sections: &mut Sections, title: String, open: Option<bool>) {
    sections.entry(title).and_modify(|known| *known = known.filter(|_| *known == open)).or_insert(open);
}

/// Whether the section made by the call of `new` at `at` starts open, as the methods up to `show` say.
/// Code elsewhere can say so for one that is kept or returned before that.
fn starts_open(m: &[u8], at: usize) -> Option<bool> {
    let mut open = Some(true);
    let mut end = matching(m, skip_ws(m, at + b"new".len()))?;
    loop {
        let dot = skip_ws(m, end + 1);
        if m.get(dot) != Some(&b'.') {
            return None;
        }
        let from = skip_ws(m, dot + 1);
        let to = from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
        let paren = skip_ws(m, to);
        let close = matching(m, paren).filter(|_| m[paren] == b'(')?;
        match &m[from..to] {
            b"initially_open" => open = norm(&m[paren + 1..close]).parse().ok(),
            b"open" | b"remember" => return None,
            b"show" => return open,
            _ => {}
        }
        end = close;
    }
}

/// The titles of the collapsible sections in `files`.
pub(super) fn titles(files: &[(String, String)]) -> Titles {
    let mut found = Titles::new();
    for (path, src) in files.iter().filter(|(_, src)| src.contains("Section::new")) {
        let (own, passed) = drawn(path, src);
        let sections = found.entry(module(path).to_owned()).or_default();
        own.into_iter().for_each(|(title, open)| add(sections, title, open));
        for (other, text) in files.iter().filter(|(other, _)| other != path && !passed.is_empty() && related(module(path), module(other))) {
            // A function of that name in the other file is another one.
            let declares = |name: &str| {
                let start = format!("fn {name}");
                text.match_indices(&start).any(|(at, _)| !text.as_bytes().get(at + start.len()).copied().is_some_and(is_ident))
            };
            let calls: Vec<&Passed> = passed.iter().filter(|(name, ..)| text.contains(name.as_str()) && !declares(name)).collect();
            if calls.is_empty() {
                continue;
            }
            let m = mask(text);
            for (at, name, _) in calls_at(&m, 0, m.len()).into_iter().filter(|(_, _, method)| !method) {
                let args = arguments(&m, at);
                for (_, i, open) in calls.iter().filter(|(own, ..)| *own == name) {
                    let Some(title) = args.get(*i).and_then(|&arg| title(text.as_bytes(), &m, arg)) else { continue };
                    // The panel of the function is the panel of the modules inside its own that call it.
                    for panel in [module(path), module(other)].into_iter().filter(|panel| around(panel, module(other))) {
                        add(found.entry(panel.to_owned()).or_default(), title.clone(), *open);
                    }
                }
            }
        }
    }
    found
}

/// The titles that a file gives to `Section::new`, and the functions that pass a parameter on to it.
fn drawn(path: &str, src: &str) -> (Vec<(String, Option<bool>)>, Vec<Passed>) {
    let file = File::new(path, src);
    let m = &file.m;
    // A `Section` of the file's own has other nodes.
    let declared = |at: &usize| [&b"struct"[..], b"enum"].iter().any(|word| m[..*at].trim_ascii_end().ends_with(word));
    if words(m, b"Section", 0, m.len()).iter().any(declared) {
        return (vec![], vec![]);
    }
    let all = callables(m);
    let mut given: Vec<(Span, Option<bool>)> = words(m, b"new", 0, m.len())
        .into_iter()
        .filter(|&at| {
            let path = norm(&m[path_start(m, at)..at]);
            path == "Section::" || path.ends_with("::Section::")
        })
        .filter_map(|at| Some((*arguments(m, at).first()?, starts_open(m, at))))
        .collect();
    let (mut titles, mut passed) = (vec![], vec![]);
    let mut next = 0;
    while let Some(&(arg, open)) = given.get(next) {
        next += 1;
        if let Some(title) = title(file.src, m, arg) {
            titles.push((title, open));
        } else if let Some((callee, index)) = parameter(m, &all, arg)
            && !passed.contains(&(callee, index, open))
        {
            passed.push((callee, index, open));
            given.extend(calls_of(&file, &all, callee).into_iter().filter_map(|(_, args)| Some((*args.get(index)?, open))));
        }
    }
    // Too many types have a function `new` to follow one into another file.
    let functions = passed.into_iter().filter(|&(callee, ..)| all[callee].scope.is_none() && all[callee].name != "new");
    (titles, functions.map(|(callee, index, open)| (all[callee].name.clone(), index, open)).collect())
}

/// The parameter that is the only local in `arg` (`title`, `title.to_owned()`, `tr(title)`).
fn parameter(m: &[u8], all: &[Callable], arg: Span) -> Option<(usize, usize)> {
    let mut names = locals(m, arg).into_iter().filter(|(_, name)| !matches!(name.as_str(), "self" | "ui" | "lang"));
    let (at, name) = names.next().filter(|_| names.next().is_none())?;
    match source(m, all, &name, at)? {
        Source::Param(callee, index) => Some((callee, index)),
        Source::Let(_) => None,
    }
}

/// The title in `arg`: its one literal (`"Font metadata"`, `tr("Font metadata")`), unless the code
/// around it makes another text of it.
fn title(src: &[u8], m: &[u8], arg: Span) -> Option<String> {
    let literals = literals_in(src, m, arg.0, arg.1);
    let [only] = literals.as_slice() else { return None };
    (!only.contains(&b'\\') && !contains(&m[arg.0..arg.1], b"format")).then(|| String::from_utf8_lossy(only).into_owned())
}

/// The text of `arg` when it is a string literal and nothing else.
fn whole_literal(src: &[u8], m: &[u8], arg: Span) -> Option<String> {
    let text = norm(&m[arg.0..arg.1]);
    (text.trim_start_matches('&') == "\"\"").then(|| title(src, m, arg)).flatten()
}

/// The path of a file without `.rs`: `a/panel` for `a/panel.rs`, `a/panel/mod.rs` and
/// `a/panel/tests.rs`.
fn module(path: &str) -> &str {
    ["/mod.rs", "/tests.rs", ".rs"].iter().find_map(|end| path.strip_suffix(end)).unwrap_or(path)
}

/// Whether the module `outer` is `inner` or a module around it. The root of a crate, which holds every
/// module, counts only for itself.
fn around(outer: &str, inner: &str) -> bool {
    outer == inner || !outer.ends_with("/src") && inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('/'))
}

/// Whether one of the modules is around the other.
fn related(a: &str, b: &str) -> bool {
    around(a, b) || around(b, a)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{related, titles};

    /// The functions of a window's file that draw a section, as the Create Font window has them.
    const WINDOW: &str = "use craft::ui::containers::Section;\nfn section(ui: &mut Ui, title: &str, body: impl FnMut(&mut Ui)) {\n    \
         section_from(ui, title, false, body);\n}\nfn section_from(ui: &mut Ui, title: &str, open: bool, body: impl FnMut(&mut Ui)) {\n    \
         Section::new(title.to_owned()).initially_open(open).show(ui, |ui, _| body(ui));\n}\n\
         fn draw(ui: &mut Ui) {\n    section(ui, tr(\"Glyph coverage\"), |ui| {});\n    Section::new(tl!(\"Advanced\")).show(ui, |ui, _| {});\n    \
         Section::new(\"Details\").initially_open(false).show(ui, |ui, _| {});\n    Section::fixed(\"Preview\").show(ui, |ui, _| {});\n}\n";
    /// A file below it that uses those functions.
    const PART: &str = "use super::*;\nfn draw(ui: &mut Ui) {\n    section_from(ui, tr(\"Font metadata\"), true, |ui| {});\n}\n";

    /// The hits of a test with `body` in the file `path`, beside the two files above.
    fn hits_at(path: &str, body: &str) -> Vec<super::Hit> {
        let test = format!("#[test]\nfn t() {{\n    let mut panel = shown();\n{body}\n    assert_eq!(panel.count(), 1);\n}}\n");
        let mut files = vec![("crates/x/src/font.rs".to_owned(), WINDOW.to_owned()), ("crates/x/src/font/window.rs".to_owned(), PART.to_owned())];
        let src = match files.iter_mut().find(|(own, _)| own == path) {
            Some((_, src)) => {
                src.push_str(&test);
                src.clone()
            }
            None => {
                files.push((path.to_owned(), test.clone()));
                test
            }
        };
        let ctx = Ctx { sections: titles(&files), ..Ctx::default() };
        lint_file(path, &src, &ctx).into_iter().filter(|h| h.rule.id() == "section-name").collect()
    }

    fn count(body: &str) -> usize {
        hits_at("crates/x/src/font/window.rs", body).len()
    }

    #[test]
    fn a_section_asked_for_by_its_title_is_found_and_its_header_passes() {
        for (body, hits) in [
            ("    let y = panel.rect(\"Font metadata\").bottom();", 1),
            ("    panel.focus(\"Font metadata\");", 1),
            ("    assert!(panel.focused(\"Glyph coverage\"));", 1),
            ("    panel.hover(\"Advanced\");", 1),
            ("    let y = panel.rect_role(\"Font metadata\", Role::BUTTON).bottom();", 0),
            ("    panel.access_role(\"Font metadata\", Role::BUTTON, AccessActionKind::Focus);", 0),
            ("    assert!(panel.shows(\"Font metadata\"));", 0),
            // It has no button.
            ("    let y = panel.rect(\"Preview\").bottom();", 0),
            // Another control.
            ("    let y = panel.rect(\"Export\").bottom();", 0),
            ("    let y = page.rect(&at(\"Font metadata\")).bottom();", 0),
        ] {
            assert_eq!(count(body), hits, "{body}");
        }
    }

    #[test]
    fn a_click_is_found_when_the_section_can_be_open() {
        for (body, hits) in [
            ("    panel.click(\"Glyph coverage\");", 0),
            ("    panel.click(\"Glyph coverage\");\n    panel.click(\"Details\");", 0),
            ("    panel.click(\"Glyph coverage\");\n    panel.click(\"Glyph coverage\");", 1),
            // The header can have closed it.
            ("    panel.click_role(\"Glyph coverage\", Role::BUTTON);\n    panel.click(\"Glyph coverage\");", 0),
            ("    panel.click(\"Glyph coverage\");\n    panel.click_role(\"Glyph coverage\", Role::BUTTON);", 0),
            // One that starts open, and one that starts closed.
            ("    panel.click(\"Advanced\");", 1),
            ("    panel.click_role(\"Advanced\", Role::BUTTON);\n    panel.click(\"Advanced\");", 0),
            ("    panel.click_role(\"Details\", Role::BUTTON);\n    panel.click(\"Details\");", 1),
            // Each panel has its own sections.
            ("    panel.click(\"Details\");\n    let mut other = shown();\n    other.click(\"Details\");", 0),
            ("    panel.click(\"Details\");\n    let mut panel = shown();\n    panel.click(\"Details\");", 0),
            ("    panel.click(\"Details\");\n    panel = shown();\n    panel.click(\"Details\");", 0),
            ("    panels[0].click(\"Details\");\n    panels[1].click(\"Details\");\n    panels[0].click(\"Details\");", 1),
            ("    let (mut panel, _) = shown();\n    panel.click(\"Details\");\n    let (mut panel, _) = shown();\n    panel.click(\"Details\");", 0),
            // The app can hold whether the section is open.
            ("    panel.click(\"Details\");\n    panel.app().ui.details = false;\n    panel.click(\"Details\");", 0),
            ("    panel.click(\"Details\");\n    fold(&mut panel);\n    panel.click(\"Details\");", 0),
            ("    panel.click(\"Details\");\n    assert!(panel.shows(\"Width\"));\n    panel.click(\"Details\");", 1),
            // A click in another branch.
            ("    if wide {\n        panel.click(\"Details\");\n    } else {\n        panel.click(\"Details\");\n    }", 0),
            ("    if wide {\n        panel.click(\"Details\");\n    }\n    panel.click(\"Details\");", 0),
            ("    panel.click(\"Details\");\n    if wide {\n        panel.click(\"Details\");\n    }", 1),
        ] {
            assert_eq!(count(body), hits, "{body}");
        }
    }

    #[test]
    fn the_methods_after_new_say_whether_a_section_starts_open() {
        for (chain, open) in [
            (".show(ui, |ui, _| {})", Some(true)),
            (".initially_open(true).show(ui, |ui, _| {})", Some(true)),
            ("\n        .id_salt(\"a\")\n        .initially_open(false)\n        .show(ui, |ui, _| {})", Some(false)),
            (".initially_open(open).show(ui, |ui, _| {})", None),
            (".open(Bind::bound(&mut open)).show(ui, |ui, _| {})", None),
            (".remember(key).show(ui, |ui, _| {})", None),
            (".show(ui, |ui, _| other.open(1))", Some(true)),
            (".id_salt(\"a\")", None),
        ] {
            let src = format!("fn draw(ui: &mut Ui) {{\n    Section::new(\"A\"){chain};\n}}\n");
            assert_eq!(titles(&[("crates/x/src/a.rs".to_owned(), src)])["crates/x/src/a"]["A"], open, "{chain}");
        }
        let both = "fn draw(ui: &mut Ui) {\n    Section::new(\"A\").show(ui);\n    Section::new(\"A\").initially_open(false).show(ui);\n}\n";
        assert_eq!(titles(&[("crates/x/src/a.rs".to_owned(), both.to_owned())])["crates/x/src/a"]["A"], None);
    }

    #[test]
    fn the_titles_come_from_the_module_of_the_test() {
        let body = "    panel.focus(\"Font metadata\");";
        for (path, hits) in [
            ("crates/x/src/font.rs", 1),
            ("crates/x/src/font/window.rs", 1),
            ("crates/x/src/font/tests.rs", 1),
            ("crates/x/src/font/tests/sizes.rs", 1),
            ("crates/x/src/other/tests.rs", 0),
            ("crates/x/src/tests.rs", 0),
            ("crates/y/src/font/tests.rs", 0),
        ] {
            assert_eq!(hits_at(path, body).len(), hits, "{path}");
        }
        assert!(!related("crates/x/src/font", "crates/x/src/font_list"), "a name that starts with the other");
        // A module that holds several panels does not draw the sections of each.
        let inside = [("crates/x/src/font/size.rs".to_owned(), "fn draw() {\n    Section::new(\"Sizes\").show(ui);\n}\n".to_owned())];
        let ctx = Ctx { sections: titles(&inside), ..Ctx::default() };
        for (path, hits) in [("crates/x/src/font/tests.rs", 0), ("crates/x/src/font/size/tests.rs", 1)] {
            let found = lint_file(path, "#[test]\nfn t() {\n    panel.focus(\"Sizes\");\n    assert_eq!(panel.count(), 1);\n}\n", &ctx);
            assert_eq!(found.iter().filter(|h| h.rule.id() == "section-name").count(), hits, "{path}");
        }
        // A function of the same name in the file is another one, and one with a longer name is not.
        for (own, found) in [("fn section_from_row() {}\n", vec!["Font metadata"]), ("fn section_from() {}\n", vec![])] {
            let files = [("crates/x/src/font.rs".to_owned(), WINDOW.to_owned()), ("crates/x/src/font/window.rs".to_owned(), format!("{PART}{own}"))];
            let titles = titles(&files);
            assert_eq!(titles.get("crates/x/src/font/window").into_iter().flat_map(|own| own.keys()).collect::<Vec<_>>(), found, "{own}");
        }
    }

    #[test]
    fn only_the_section_of_the_framework_counts() {
        for (src, found) in [
            ("fn draw(ui: &mut Ui) {\n    craft::ui::containers::Section::new(\"A\").show(ui);\n}\n", vec!["A"]),
            ("struct Section;\nfn draw() {\n    Section::new(\"A\");\n}\n", vec![]),
            ("fn draw() {\n    PrintSection::new(\"A\");\n}\n", vec![]),
            ("fn draw() {\n    // Section::new(\"A\")\n    show(\"Section::new\");\n}\n", vec![]),
            ("fn draw(n: u8) {\n    Section::new(format!(\"A {n}\"));\n}\n", vec![]),
        ] {
            let own: Vec<_> = titles(&[("crates/x/src/a.rs".to_owned(), src.to_owned())]).into_values().flatten().map(|(title, _)| title).collect();
            assert_eq!(own, found, "{src}");
        }
    }

    #[test]
    fn a_test_in_the_interfaces_test_crates_drives_the_panel_of_the_same_path() {
        let panel = "fn draw(ui: &mut Ui) {\n    Section::new(\"Advanced\").show(ui);\n}\n";
        let ctx = Ctx { sections: titles(&[("crates/ui-egui/src/panels/trace.rs".to_owned(), panel.to_owned())]), ..Ctx::default() };
        let test = "#[test]\nfn t() {\n    panel.focus(\"Advanced\");\n    assert_eq!(panel.count(), 1);\n}\n";
        for (path, hits) in [
            ("crates/ui-egui-tests-panels/src/panels/trace/tests.rs", 1),
            ("crates/ui-egui-tests-panels/src/panels/trace.rs", 1),
            ("crates/ui-egui/src/panels/trace/tests.rs", 1),
            ("crates/ui-egui-tests-panels/src/panels/layers/tests.rs", 0),
            ("crates/engine-tests-draw/src/panels/trace/tests.rs", 0),
        ] {
            let found = lint_file(path, test, &ctx);
            assert_eq!(found.iter().filter(|h| h.rule.id() == "section-name").count(), hits, "{path}");
        }
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let at = "crates/x/src/font/tests.rs";
        let body = "    panel.focus(\n        \"Font metadata\",\n    );";
        let found = hits_at(at, body);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(4, "t")]);
        assert!(touches(&found[0], Some(&[5].into())), "the title");
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("section-name") && failed.contains("Role::BUTTON"), "{failed}");
        assert_eq!(hits_at(at, &format!("    // test-lint: allow section-name the region is under test\n{body}")).len(), 0);
    }
}
