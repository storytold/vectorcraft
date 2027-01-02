//! The `kept-renderer` rule: a renderer in a `static` that the close of a document does not empty.
//!
//! A `vectorcraft_render::Renderer` keeps the objects it drew, and what it made of them, for its next
//! frames. One in a `static` or a `thread_local!` lives as long as its thread, so it keeps the objects of a
//! closed document. When a document closes, `release_kept_renderers` empties each
//! `vectorcraft_render::KeptRenderer` of the thread, and only those.
//!
//! The rule reads the type of each `static` in the code that ships, in each build by itself ([`builds`]).
//! It finds the renderer inside other types (`RefCell<Option<Renderer>>`) and through the type aliases,
//! structs, and enums that the file declares. It follows names through at most eight imports. A `Weak`
//! keeps nothing, and neither does the type of a function that takes a renderer. The arguments of a type
//! of the file count as held, whatever the type does with them. The length of an array and a constant in
//! braces do not. The rule does not read a default type argument (`struct Cache<T = Renderer>`).
//!
//! It does not find a renderer in a type that another file declares or exports again, one that a path leads
//! to through an inline module (`preview::Cache`, `super::Cache`), or one in a value that is no `static`,
//! such as the canvas or a render worker. It leaves out `crates/render`, which holds the list of the kept
//! renderers.

use std::collections::{BTreeMap, BTreeSet};

use super::flow::Span;
use super::loops::shipped;
use super::random_source::{in_scope, visible_import};
use super::thread_spawn::{Import, builds, imports};
use super::types::{declared, fields, name_len, plain_name, type_at};
use super::{
    CfgSpan, File, Hit, Rule, angle_end, blank, cfg_spans_of, contains, enclosing_block, enclosing_open, generic_place, generic_span, matching,
    skip_ws, stringify_args, words,
};

/// The crate and the name of the renderer.
const RENDERER: [&str; 2] = ["vectorcraft_render", "Renderer"];

/// How many imports a name is followed through.
const STEPS: usize = 8;

/// The name of a type that a file declares, and the brace of the block or the module that declares it.
type OwnName = (String, Option<usize>);

/// A type that a value of a type of the file holds.
#[derive(Clone, Copy)]
struct Held {
    ty: Span,
    /// The angle brackets of the generic parameters that the type of the file declares.
    generics: Option<Span>,
}

/// Returns one hit for each `static` that ships and holds a renderer in some build, using the `cfg`s the module inherits.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let may_hold = contains(&file.m, b"static") && contains(&file.m, RENDERER[1].as_bytes());
    if !may_hold || file.path.starts_with("crates/render/") {
        return vec![];
    }
    let Some(mut m) = shipped(file, module_cfgs) else { return vec![] };
    for (open, close) in stringify_args(&m, 0, m.len()) {
        blank(&mut m, open + 1, close);
    }
    let mut cfgs = cfg_spans_of(&file.m, file.src, true);
    cfgs.extend(module_cfgs.iter().cloned().map(|pred| CfgSpan { pred, at: 0, end: 0, span: (0, m.len()) }));
    // One static can be in several builds.
    let mut found = BTreeMap::new();
    for code in builds(&m, &cfgs) {
        let types = Types::new(&code);
        let kept = statics(&code).into_iter().filter(|&(_, _, ty)| types.holds(Held { ty, generics: None }, &mut BTreeSet::new()));
        found.extend(kept.map(|(at, name, _)| (at, name)));
    }
    found
        .into_iter()
        .map(|(at, name)| {
            let note = format!("`{name}` keeps the objects of closed documents: nothing empties its renderer when a document closes");
            file.hit(at, Rule::KeptRenderer, "", note)
        })
        .collect()
}

/// Every `static` of `m`, also in a `thread_local!`: where it is, its name and its type.
fn statics(m: &[u8]) -> Vec<(usize, String, Span)> {
    let read = |at: usize| {
        // The lifetime `'static`.
        if m[..at].ends_with(b"'") {
            return None;
        }
        let mut from = skip_ws(m, at + "static".len());
        if &m[from..from + name_len(m, from)] == b"mut" {
            from = skip_ws(m, from + "mut".len());
        }
        let end = from + name_len(m, from);
        let colon = skip_ws(m, end);
        // Not the closure `static || …`.
        if end == from || m.get(colon) != Some(&b':') {
            return None;
        }
        let ty = type_at(m, colon + 1)?;
        Some((at, String::from_utf8_lossy(&m[from..end]).into_owned(), (ty.at, ty.end)))
    };
    words(m, b"static", 0, m.len()).into_iter().filter_map(read).collect()
}

/// The type aliases, the structs and the enums that `m` declares, each with the types that a value of it holds.
fn own_types(m: &[u8]) -> BTreeMap<OwnName, Vec<Held>> {
    let around = |at: usize| enclosing_block(m, at).map(|(open, _)| open);
    let mut lists: BTreeMap<OwnName, Span> = BTreeMap::new();
    for keyword in [&b"struct"[..], b"enum"] {
        for at in words(m, keyword, 0, m.len()) {
            let (from, end) = plain_name(m, skip_ws(m, at + keyword.len()));
            if let Some(list) = generic_span(m, end, m.len()) {
                lists.insert((String::from_utf8_lossy(&m[from..end]).into_owned(), around(at)), list);
            }
        }
    }
    let mut own: BTreeMap<OwnName, Vec<Held>> = BTreeMap::new();
    for (name, open) in declared(m) {
        // The variants of an enum are `Kind::Variant`, inside the block of the enum.
        let (name, block) = match name.split_once("::") {
            Some((kind, _)) => (kind.to_owned(), around(open).and_then(around)),
            None => (name, around(open)),
        };
        let held = fields(m, open).unwrap_or_default();
        let name = (name, block);
        let generics = lists.get(&name).copied();
        own.entry(name).or_default().extend(held.iter().map(|field| Held { ty: (field.ty.at, field.ty.end), generics }));
    }
    for at in words(m, b"type", 0, m.len()) {
        let (from, end) = plain_name(m, skip_ws(m, at + "type".len()));
        let mut next = skip_ws(m, end);
        if m.get(next) == Some(&b'<') {
            next = skip_ws(m, angle_end(m, next));
        }
        if m.get(next) == Some(&b'=')
            && let Some(ty) = type_at(m, next + 1)
        {
            let held = Held { ty: (ty.at, ty.end), generics: generic_span(m, end, m.len()) };
            own.entry((String::from_utf8_lossy(&m[from..end]).into_owned(), around(at))).or_default().push(held);
        }
    }
    own
}

/// What a path in a type names.
enum Named {
    /// A type of the file.
    Own(OwnName),
    /// The path from its crate, as far as the imports of the file tell.
    Path(Vec<String>),
}

/// What the names of types stand for in one build of a file.
struct Types<'a> {
    /// The code of the build.
    m: &'a [u8],
    /// The imports, without the `*` ones of other crates than the renderer's.
    imports: Vec<Import>,
    /// The types of the file ([`own_types`]).
    own: BTreeMap<OwnName, Vec<Held>>,
}

impl<'a> Types<'a> {
    fn new(m: &'a [u8]) -> Self {
        let (every, named): (Vec<Import>, Vec<Import>) = imports(m).into_iter().partition(|import| import.name == "*");
        let mut types = Self { m, imports: named, own: own_types(m) };
        let of_renderer = |import: &Import| {
            // The first name of a path with a leading `::` is a crate.
            let path = if import.absolute { Named::Path(import.path.clone()) } else { types.named(import.path.clone(), import.span.0) };
            matches!(path, Named::Path(path) if path == RENDERER[..1])
        };
        let every: Vec<Import> = every.into_iter().filter(of_renderer).collect();
        types.imports.extend(every);
        types
    }

    /// Whether a value of the type `held` holds a renderer. `seen` has the types of the file that were read already.
    fn holds(&self, held: Held, seen: &mut BTreeSet<OwnName>) -> bool {
        let m = self.m;
        let (mut at, to) = held.ty;
        while at < to {
            let word = &m[at..at + name_len(m, at)];
            match word {
                b"" if m[at] == b'\'' => at += 1 + name_len(m, at + 1),
                // The length of an array and a constant in braces are values, which the type does not hold.
                b"" if m[at] == b';' => at = enclosing_open(m, at).and_then(|open| matching(m, open)).unwrap_or(to),
                b"" if m[at] == b'{' => at = matching(m, at).unwrap_or(to),
                b"" => at += 1,
                // What a function takes or returns is not held.
                b"fn" | b"dyn" | b"for" | b"unsafe" | b"extern" => at = type_at(m, at).map_or(to, |ty| ty.end),
                _ => {
                    let (path, end) = path_at(m, at);
                    // A parameter stands for an argument, which is read where the type is used.
                    if held.generics.is_some_and(|list| generic_place(m, list, path[0].as_bytes(), false).is_some()) {
                        at = end;
                        continue;
                    }
                    let named = self.named(path, at);
                    let holds = match &named {
                        Named::Own(own) => seen.insert(own.clone()) && self.own[own].iter().any(|&held| self.holds(held, seen)),
                        Named::Path(path) => *path == RENDERER,
                    };
                    if holds {
                        return true;
                    }
                    let keeps_nothing =
                        matches!(&named, Named::Path(path) if matches!(path.last().map(String::as_str), Some("Weak" | "PhantomData")));
                    at = if keeps_nothing && m.get(end) == Some(&b'<') { angle_end(m, end) } else { end };
                }
            }
        }
        false
    }

    /// What the `path` at `at` names, through the imports that the code there sees.
    fn named(&self, mut path: Vec<String>, mut at: usize) -> Named {
        for _ in 0..STEPS {
            let selves = path.iter().take_while(|part| *part == "self").count();
            path.drain(..selves);
            let Some(first) = path.first() else { break };
            let import = visible_import(self.m, &self.imports, at, first);
            // The type and the import of the inner block hide those of the blocks around it.
            if path.len() == 1
                && let Some(own) = self.own_type(first, at)
                && import.is_none_or(|import| import.block <= own.1)
            {
                return Named::Own(own);
            }
            let Some(import) = import else {
                if path.len() == 1 && visible_import(self.m, &self.imports, at, "*").is_some() {
                    path.insert(0, RENDERER[0].to_owned());
                }
                break;
            };
            // `use vectorcraft_render;` names the crate, and so does a path with a leading `::`.
            let is_whole = import.absolute || import.path.first() == path.first();
            path = [&import.path, &path[1..]].concat();
            at = import.span.0;
            if is_whole {
                break;
            }
        }
        Named::Path(path)
    }

    /// The type `name` of the file that the code at `at` sees.
    fn own_type(&self, name: &str, at: usize) -> Option<OwnName> {
        in_scope(self.m, at, |block| {
            let own = (name.to_owned(), block);
            self.own.contains_key(&own).then_some(own)
        })
    }
}

/// The names of the path at `at`, and where it ends or its arguments start.
fn path_at(m: &[u8], at: usize) -> (Vec<String>, usize) {
    let mut path = vec![];
    let mut from = at;
    loop {
        let end = from + name_len(m, from);
        path.push(String::from_utf8_lossy(&m[from..end]).into_owned());
        if !m[end..].starts_with(b"::") || name_len(m, end + 2) == 0 {
            return (path, end);
        }
        from = end + 2;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::*;

    fn hits_in(path: &str, src: &str, ctx: &Ctx) -> Vec<Hit> {
        lint_file(path, src, ctx).into_iter().filter(|h| h.rule == Rule::KeptRenderer).collect()
    }

    fn lines(src: &str) -> Vec<usize> {
        hits_in("crates/ui-egui/src/panels/x.rs", src, &Ctx::default()).iter().map(|h| h.line).collect()
    }

    #[test]
    fn a_renderer_in_a_static_is_reported() {
        for (src, found) in [
            ("thread_local! {\n    static R: RefCell<vectorcraft_render::Renderer> = RefCell::new(vectorcraft_render::Renderer::new());\n}\n", 2),
            // In a function, and next to a static that holds none.
            (
                "fn f() {\n    thread_local! {\n        static N: Cell<u8> = const { Cell::new(0) };\n        pub static R: RefCell<Option<Box<::vectorcraft_render::Renderer>>> = const { RefCell::new(None) };\n    }\n}\n",
                4,
            ),
            ("static mut R: Option<vectorcraft_render::Renderer> = None;\n", 1),
            // Beside a lifetime and a function that takes a renderer.
            ("static R: (&'static str, fn(&mut u8), vectorcraft_render::Renderer) = make();\n", 1),
        ] {
            assert_eq!(lines(src), [found], "{src}");
        }
    }

    #[test]
    fn imports_lead_to_the_renderer() {
        for (import, name) in [
            ("vectorcraft_render::{RenderOptions, Renderer}", "Renderer"),
            ("vectorcraft_render::Renderer as Painter", "Painter"),
            ("vectorcraft_render as render", "render::Renderer"),
            ("vectorcraft_render::{self as render}", "render::Renderer"),
            ("vectorcraft_render", "vectorcraft_render::Renderer"),
            ("vectorcraft_render::*", "Renderer"),
            ("::vectorcraft_render::*", "Renderer"),
            ("vectorcraft_render as render; use render::*", "Renderer"),
            ("vectorcraft_render as render; use self::render::*", "Renderer"),
        ] {
            let src = format!("use {import};\nfn f() {{\n    thread_local! {{\n        static R: RefCell<{name}> = make();\n    }}\n}}\n");
            assert_eq!(lines(&src), [4], "{src}");
        }
        for import in ["eframe::Renderer", "egui_wgpu::*", "egui_wgpu as render; use render::*", "vectorcraft_render::KeptRenderer as Renderer"] {
            let src = format!("use {import};\nthread_local! {{\n    static R: RefCell<Renderer> = make();\n}}\n");
            assert_eq!(lines(&src), [0; 0], "{src}");
        }
    }

    #[test]
    fn types_of_the_file_lead_to_the_renderer() {
        for declared in [
            "type Held = RefCell<vectorcraft_render::Renderer>;",
            "struct Held { size: u8, renderer: Option<vectorcraft_render::Renderer> }",
            "struct Held(u8, Inner); enum Inner { None, Some(Box<vectorcraft_render::Renderer>) }",
            // A type that holds itself.
            "struct Held { next: Option<Box<Held>>, renderer: vectorcraft_render::Renderer }",
        ] {
            let src = format!("{declared}\nthread_local! {{\n    static H: Held = make();\n}}\n");
            assert_eq!(lines(&src), [3], "{src}");
        }
        for declared in [
            "struct Held { next: Option<Box<Held>> } struct Other { renderer: vectorcraft_render::Renderer }",
            "type Held = Box<dyn FnOnce(&mut vectorcraft_render::Renderer) -> u8>;",
            // A type of the file with the name of the renderer hides the one of a `*` import.
            "use vectorcraft_render::*; struct Renderer(u8); struct Held(Renderer);",
        ] {
            let src = format!("{declared}\nthread_local! {{\n    static H: Held = make();\n}}\n");
            assert_eq!(lines(&src), [0; 0], "{src}");
        }
    }

    #[test]
    fn a_generic_parameter_is_read_with_its_argument() {
        for declared in [
            "struct Cache<Renderer> { value: Renderer }",
            "struct Cache<'a, const N: usize, Renderer: Draw>(&'a [Renderer; N]);",
            "enum Cache<Renderer> { None, Some(Box<Renderer>) }",
            "type Cache<Renderer> = RefCell<Option<Renderer>>;",
            // A raw name.
            "struct r#Cache<Renderer>(Renderer);",
            "enum r#Cache<Renderer> { None, Some(Box<Renderer>) }",
            "type r#Cache<Renderer> = RefCell<Option<Renderer>>;",
        ] {
            for (argument, found) in [("u8", vec![]), ("Renderer", vec![3])] {
                let src = format!("use vectorcraft_render::Renderer;\n{declared}\nstatic A: Cache<{argument}> = make();\n");
                assert_eq!(lines(&src), found, "{src}");
            }
        }
        // The parameter of one type is a plain name in another.
        let src =
            "use vectorcraft_render::Renderer;\nstruct Cache<Renderer>(Renderer, Inner);\nstruct Inner(Renderer);\nstatic A: Cache<u8> = make();\n";
        assert_eq!(lines(src), [4]);
    }

    #[test]
    fn a_constant_in_a_type_is_not_held() {
        for (ty, found) in [
            ("[u8; std::mem::size_of::<Renderer>()]", vec![]),
            ("([[u8; size_of::<Renderer>()]; 2], u8)", vec![]),
            ("Bytes<{ size_of::<Renderer>() }>", vec![]),
            ("[Option<Renderer>; 2]", vec![2]),
            ("([u8; size_of::<Renderer>()], Renderer)", vec![2]),
        ] {
            let src = format!("use vectorcraft_render::Renderer;\nstatic A: {ty} = make();\n");
            assert_eq!(lines(&src), found, "{src}");
        }
    }

    #[test]
    fn names_are_read_in_their_block_and_build() {
        for (src, found) in [
            // Two modules with a type of one name.
            (
                "mod a {\n    struct Cache(u8);\n    static A: Cache = make();\n}\nmod b {\n    struct Cache(vectorcraft_render::Renderer);\n    static B: Cache = make();\n}\n",
                vec![7],
            ),
            // The type of a function hides the import of the file.
            (
                "use vectorcraft_render::Renderer;\nfn f() {\n    struct Renderer(u8);\n    static A: Renderer = make();\n}\nstatic B: Renderer = make();\n",
                vec![6],
            ),
            ("use vectorcraft_render::Renderer as Painter;\nuse self::Painter as Preview;\nstatic A: Preview = make();\n", vec![3]),
            (
                "#[cfg(windows)]\nuse vectorcraft_render::KeptRenderer as Cache;\n#[cfg(not(windows))]\nuse vectorcraft_render::Renderer as Cache;\nstatic A: Cache = make();\n",
                vec![5],
            ),
            (
                "use vectorcraft_render as render;\n#[cfg(windows)]\nuse vectorcraft_render::Renderer as Cache;\n\
                 #[cfg(not(windows))]\nuse render::Renderer as Cache;\nstatic A: Cache = make();\n",
                vec![6],
            ),
            // A `*` import of another crate beside the renderer's.
            ("use egui::*;\nuse vectorcraft_render::*;\nstatic A: Renderer = make();\n", vec![3]),
            ("use std::rc::Weak as WeakRc;\nstatic A: Option<WeakRc<vectorcraft_render::Renderer>> = make();\n", vec![]),
            ("type Weak<T> = Box<T>;\nstatic A: Weak<vectorcraft_render::Renderer> = make();\n", vec![2]),
            ("const TEXT: &str = stringify!(static A: vectorcraft_render::Renderer = make(););\n", vec![]),
        ] {
            assert_eq!(lines(src), found, "{src}");
        }
    }

    #[test]
    fn a_renderer_that_goes_away_is_not_reported() {
        for src in [
            "thread_local! {\n    static R: vectorcraft_render::KeptRenderer = vectorcraft_render::KeptRenderer::new();\n}\n",
            "thread_local! {\n    static R: RefCell<Vec<Weak<RefCell<vectorcraft_render::Renderer>>>> = make();\n}\n",
            "static DRAW: fn(&mut vectorcraft_render::Renderer) = draw;\n",
            "fn f(name: &'static str) -> u8 {\n    let mut r: vectorcraft_render::Renderer = vectorcraft_render::Renderer::new();\n    r.draw(name)\n}\n",
            // Test code.
            "#[cfg(test)]\nmod tests {\n    thread_local! {\n        static R: RefCell<vectorcraft_render::Renderer> = make();\n    }\n}\n",
        ] {
            assert_eq!(lines(src), [0; 0], "{src}");
        }
        let src = "thread_local! {\n    static R: RefCell<vectorcraft_render::Renderer> = make();\n}\n";
        for (path, found) in [("crates/render/src/x.rs", 0), ("crates/engine/src/x.rs", 1), ("crates/engine/src/tests/x.rs", 0)] {
            assert_eq!(hits_in(path, src, &Ctx::default()).len(), found, "{path}");
        }
        let path = "crates/engine/src/x.rs";
        let ctx = Ctx { module_cfgs: [(path.to_owned(), vec!["test".to_owned()])].into(), ..Ctx::default() };
        assert_eq!(hits_in(path, src, &ctx), []);
        // A module of the Windows build, where the name is another type.
        let ctx = Ctx { module_cfgs: [(path.to_owned(), vec!["windows".to_owned()])].into(), ..Ctx::default() };
        let src = "#[cfg(windows)]\nuse vectorcraft_render::KeptRenderer as Cache;\n#[cfg(not(windows))]\nuse vectorcraft_render::Renderer as Cache;\nstatic A: Cache = make();\n";
        assert_eq!(hits_in(path, src, &ctx), []);
    }

    #[test]
    fn the_hit_names_the_static_and_takes_a_reason() {
        let src = "thread_local! {\n    static THUMBS: RefCell<vectorcraft_render::Renderer> = make();\n}\n";
        let found = hits_in("crates/ui-dialogs/src/x.rs", src, &Ctx::default());
        assert!(found[0].note.contains("`THUMBS`"), "{}", found[0].note);
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("kept-renderer") && failed.contains("KeptRenderer"), "{failed}");
        let allowed = src.replace("    static", "    // test-lint: allow kept-renderer it draws only the app's own icons\n    static");
        assert_eq!(lines(&allowed), [0; 0]);
        let bare = src.replace("    static", "    // test-lint: allow kept-renderer\n    static");
        assert_eq!(lines(&bare), [3], "an allow comment needs a reason");
    }
}
