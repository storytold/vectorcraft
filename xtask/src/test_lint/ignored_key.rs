//! The `ignored-key` rule: a source for a shared widget that gives the same answer for every key.
//!
//! ```text
//! impl GlyphSource for Glyphs {
//!     fn cells(&self, _family: &str, _style: &str, category: &str) -> Vec<GlyphCell> {
//!         self.face.cells(category)
//!     }
//! }
//! ```
//!
//! The widget asks for the glyphs of a font and gets those of the font that `self` holds. While the two differ, such as
//! in the first frame after a change of the font, it shows the glyphs of one font under the name of the other, and keeps
//! them for that name.
//!
//! The rule reads the code that ships. In an `impl` of a trait that a `use` of the file or the path in the head takes
//! from a `craft` crate, it reports a method whose parameter is `_family`, `_style` or `_key` ([`NAMES`]), and one of
//! [`ASKED`] with a bare `_` in a place that says what the widget asks for. It does not report the methods of
//! [`REVISIONS`], the traits of this repository or the default body of a trait. A trait that comes through a `*`
//! import is not read.

use super::flow::{Callable, callables, trait_end};
use super::loops::shipped;
use super::random_source::visible_import;
use super::shared_process::type_head;
use super::thread_spawn::{Import, imports};
use super::{File, Hit, Rule, angle_end, contains, norm, skip_ws, words};

/// The ignored parameters that say what a method is asked for.
const NAMES: [&str; 3] = ["_family", "_key", "_style"];

/// A method that answers for what some of its parameters name: the trait, the method, and the name and place of each of
/// these parameters after `self`.
type Asked = (&'static str, &'static str, &'static [(&'static str, usize)]);

/// The methods of the shared traits that answer for a font or a key.
const ASKED: [Asked; 9] = [
    ("GlyphSource", "alternates", &FONT),
    ("GlyphSource", "categories", &FONT),
    ("GlyphSource", "category_groups", &[("family", 1), ("style", 2)]),
    ("GlyphSource", "cells", &FONT),
    ("GlyphSource", "describe", &FONT),
    ("GlyphSource", "glyph", &FONT),
    ("GlyphSource", "names", &FONT),
    ("GlyphSource", "own_colors", &FONT),
    ("ThumbSource", "render", &[("key", 0)]),
];

/// The places of a font in most methods of `GlyphSource`.
const FONT: [(&str, usize); 2] = [("family", 0), ("style", 1)];

/// The methods that tell whether the picture of a key is still right. The widget keeps the pictures by their keys, so a
/// source that holds what it draws needs only the revision of that.
const REVISIONS: [(&str, &str); 2] = [("ThumbSource", "revision"), ("ThumbSource", "revision_guard")];

/// Finds the methods of a shared trait that ignore what they are asked for.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let Some(m) = shipped(file, module_cfgs).filter(|m| contains(m, b"craft")) else { return vec![] };
    let m = m.as_slice();
    let imports = imports(m);
    let is_unused = |param: &String| param == "_" || NAMES.contains(&param.as_str());
    let mut hits = vec![];
    for method in callables(m).iter().filter(|callable| callable.scope.is_none() && callable.params.iter().any(is_unused)) {
        let at = method.span.0;
        let Some(of) = trait_of(m, at).and_then(|path| name_in_craft(m, &path, at, &imports)) else { continue };
        let ignored = ignored(method, &of);
        if ignored.is_empty() {
            continue;
        }
        let mut hit = file.hit(at, Rule::IgnoredKey, "", format!("`{}` of `{of}` ignores {}", method.name, ignored.join(" and ")));
        hit.last = file.lines.of(method.body.0);
        hits.push(hit);
    }
    hits
}

/// The parameters of the method of the trait `of` that say what it is asked for, and that it ignores.
fn ignored(method: &Callable, of: &str) -> Vec<String> {
    let is_method = |&(name, own): &(&str, &str)| name == of && own == method.name;
    if REVISIONS.iter().any(is_method) {
        return vec![];
    }
    let places = ASKED.iter().find(|&&(name, own, _)| is_method(&(name, own))).map_or(&[][..], |&(_, _, places)| places);
    let named = |(place, param): (usize, &String)| {
        let asked = places.iter().find(|&&(_, at)| param == "_" && at + 1 == place).map(|&(name, _)| name);
        let name = asked.or_else(|| NAMES.contains(&param.as_str()).then(|| &param[1..]))?;
        Some(format!("`{name}`"))
    };
    method.params.iter().enumerate().filter_map(named).collect()
}

/// The path of the trait whose `impl` holds the function at `at`, as its head writes it, without the type arguments.
fn trait_of(m: &[u8], at: usize) -> Option<String> {
    let head = type_head(m, at)?;
    let end = trait_end(m, head)?;
    let after = skip_ws(m, words(m, b"impl", head.0, end).first()? + "impl".len());
    let from = if m[after] == b'<' { skip_ws(m, angle_end(m, after)) } else { after };
    let to = (from..end).find(|&at| m[at] == b'<').unwrap_or(end);
    Some(norm(&m[from..to]))
}

/// The name that the trait has in its `craft` crate, for the path that the code at `at` gives it: `ThumbSource` for
/// `textures::ThumbSource`, and for `Pictures` after `use craft::ui::ThumbSource as Pictures;`. `None` for the trait of
/// another crate.
fn name_in_craft(m: &[u8], path: &str, at: usize, imports: &[Import]) -> Option<String> {
    let path = path.trim_start_matches("::");
    let (first, rest) = path.split_once("::").unwrap_or((path, ""));
    let own = rest.rsplit("::").next().filter(|name| !name.is_empty()).map(str::to_owned);
    if is_crafts(first) {
        return own;
    }
    let import = visible_import(m, imports, at, first).filter(|import| import.path.first().is_some_and(|first| is_crafts(first)))?;
    own.or_else(|| import.path.last().cloned())
}

/// Whether the name is the one of a `craft` crate.
fn is_crafts(name: &str) -> bool {
    name == "craft" || name.starts_with("craft_")
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    const PANEL: &str = "crates/ui-egui/src/panels/glyphs.rs";

    fn hits_in(path: &str, src: &str) -> Vec<super::Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "ignored-key").collect()
    }

    /// The notes of the hits for `methods` in an `impl` of the trait that `import` takes into the file.
    fn notes(import: &str, head: &str, methods: &str) -> Vec<String> {
        hits_in(PANEL, &format!("{import}\n\nimpl {head} {{\n{methods}\n}}\n")).into_iter().map(|hit| hit.note).collect()
    }

    const GLYPHS: &str = "use craft::font_manager::glyphs::{GlyphCell, GlyphSource};";
    const PICTURES: &str = "use craft::ui::primitives::textures::{\n    Revision, ThumbRender, ThumbRequest,\n    ThumbSource,\n};";

    #[test]
    fn a_source_that_ignores_what_it_is_asked_for_is_reported() {
        for (import, head, method, note) in [
            (
                GLYPHS,
                "GlyphSource for Glyphs",
                "    fn cells(&self, _family: &str, _style: &str, category: &str) -> Vec<GlyphCell> {\n        self.all(category)\n    }",
                "`cells` of `GlyphSource` ignores `family` and `style`",
            ),
            (
                GLYPHS,
                "GlyphSource for Glyphs",
                "    fn glyph(&self, family: &str, _: &str, cell: GlyphCell, _: u32) -> Option<Image> {\n        self.image(family, cell)\n    }",
                "`glyph` of `GlyphSource` ignores `style`",
            ),
            (
                GLYPHS,
                "GlyphSource for Glyphs",
                "    fn category_groups(&self, _: &Words, _: &str, style: &str) -> Groups {\n        self.groups(style)\n    }",
                "`category_groups` of `GlyphSource` ignores `family`",
            ),
            (
                PICTURES,
                "<K: Hash> ThumbSource<K> for Picture<'_, K>",
                "    fn render(&self, _: &K, request: &ThumbRequest) -> ThumbRender {\n        draw(self.art, request.side)\n    }",
                "`render` of `ThumbSource` ignores `key`",
            ),
            (
                "",
                "craft::ui::primitives::ThumbSource<(String, bool)> for Picture",
                "    fn render(&self, _key: &(String, bool), _: &ThumbRequest) -> ThumbRender {\n        self.ready()\n    }",
                "`render` of `ThumbSource` ignores `key`",
            ),
            // The name of a module, and another name for the trait.
            (
                "use craft::ui::primitives::textures;",
                "textures::ThumbSource<Key> for Picture",
                "    fn render(&self, _: &Key, _: &textures::ThumbRequest) -> textures::ThumbRender {\n        self.ready()\n    }",
                "`render` of `ThumbSource` ignores `key`",
            ),
            (
                "use craft::ui::primitives::textures::{ThumbRender, ThumbRequest, ThumbSource as Pictures};",
                "Pictures<Key> for Picture",
                "    fn render(&self, _: &Key, _: &ThumbRequest) -> ThumbRender {\n        self.ready()\n    }",
                "`render` of `ThumbSource` ignores `key`",
            ),
            (
                "use craft_files::Store;",
                "Store for Files",
                "    fn read(&self, _key: &str) -> Vec<u8> {\n        self.bytes.clone()\n    }",
                "`read` of `Store` ignores `key`",
            ),
        ] {
            assert_eq!(notes(import, head, method), [note], "{method}");
        }
    }

    #[test]
    fn a_source_that_reads_its_key_or_is_not_asked_for_one_is_not_reported() {
        for (import, head, method) in [
            (
                GLYPHS,
                "GlyphSource for Glyphs",
                "    fn cells(&self, family: &str, style: &str, _: &str) -> Vec<GlyphCell> {\n        self.of(family, style)\n    }",
            ),
            (GLYPHS, "GlyphSource for Glyphs", "    fn revision(&self) -> u64 {\n        self.revision\n    }"),
            (
                PICTURES,
                "ThumbSource<Key> for Picture",
                "    fn render(&self, key: &Key, _request: &ThumbRequest) -> ThumbRender {\n        draw(key)\n    }",
            ),
            // Whether a kept picture is still right.
            (
                PICTURES,
                "ThumbSource<Key> for Picture",
                "    fn revision(&self, _key: &Key, _: &ThumbRequest) -> Revision {\n        self.revision\n    }\n\n    fn revision_guard(&self, _key: &Key, _: &ThumbRequest) -> Guard {\n        self.guard()\n    }",
            ),
            // A trait of this repository, also beside one of `craft` in another module, and a type without a trait.
            ("use super::Library;", "Library for Brushes", "    fn rows(&self, _key: &str) -> Vec<Row> {\n        vec![]\n    }"),
            (
                "mod shared {\n    pub use craft::ui::Library;\n}\nuse super::Library;",
                "Library for Brushes",
                "    fn rows(&self, _key: &str) -> Vec<Row> {\n        vec![]\n    }",
            ),
            (GLYPHS, "Glyphs", "    fn cells(&self, _family: &str) -> Vec<GlyphCell> {\n        vec![]\n    }"),
            // A function in a method.
            (
                PICTURES,
                "ThumbSource<Key> for Picture",
                "    fn render(&self, key: &Key, _: &ThumbRequest) -> ThumbRender {\n        fn plain(_key: &Key) {}\n        draw(key)\n    }",
            ),
        ] {
            assert_eq!(notes(import, head, method), [""; 0], "{method}");
        }
        let default = "use craft::ui::Widget;\n\npub trait Rows {\n    fn rows(&self, _key: &str) -> Vec<Widget> {\n        vec![]\n    }\n}\n";
        assert_eq!(hits_in(PANEL, default), []);
    }

    #[test]
    fn the_hit_covers_the_parameters_and_takes_a_reason() {
        let src = format!(
            "{GLYPHS}\n\nimpl GlyphSource for Glyphs {{\n    /// The cells.\n    fn cells(\n        &self,\n        _family: &str,\n        style: &str,\n    ) -> Vec<GlyphCell> {{\n        self.all(style)\n    }}\n}}\n"
        );
        let hits = hits_in(PANEL, &src);
        assert_eq!(hits.iter().map(|hit| (hit.line, hit.last)).collect::<Vec<_>>(), [(5, 9)]);
        assert!(touches(&hits[0], Some(&[7].into())), "a parameter");
        assert!(!touches(&hits[0], Some(&[10].into())), "the body");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("ignored-key") && failed.contains("allow comment"), "{failed}");
        let allowed = src.replace("    fn cells(", "    // test-lint: allow ignored-key the source is made for one font\n    fn cells(");
        assert_ne!(src, allowed);
        assert_eq!(hits_in(PANEL, &allowed), []);
        // The code of a test.
        for path in ["crates/ui-egui/src/panels/tests_glyphs.rs", "xtask/src/glyphs.rs"] {
            assert_eq!(hits_in(path, &src), [], "{path}");
        }
        assert_eq!(hits_in(PANEL, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }
}
