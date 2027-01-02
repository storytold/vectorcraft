//! The parameters that each built-in effect takes, from the effects' source.
//!
//! `effect.apply` refuses a key of its `params` that is neither in the effect's dialog defaults nor in
//! the object that its params text starts with (`check_effect_params` in
//! `crates/engine/src/cmd/params.rs`). An effect is declared by a call of a closure that gives an
//! `EffectInfo` and has parameters named `id`, `params` and `defaults`, as `g(…)` of `catalog.rs`. The
//! id and the text are string literals or constants, or a local whose value is a `match` with a literal
//! in each arm, and the defaults are a `json!` with literal keys. An effect declared in another way is
//! left out.

use std::collections::{BTreeSet, HashMap};

use super::command_params::{Params, listed_keys, object};
use super::command_specs::{constant_names, constants, text_of};
use super::flow::{Callable, Source, Span, arguments, callables, called, source, unborrowed};
use super::{File, calls_at, contains, is_ident, is_test_file, mask, matching, skip_ws, split_args};

/// The string constants of a file. `None` for a constant whose value is not read.
type Texts = HashMap<String, Option<String>>;

struct Code<'a> {
    path: &'a str,
    src: &'a str,
    m: Vec<u8>,
    texts: Texts,
}

/// Where a closure that gives an `EffectInfo` takes the id, the text and the defaults.
struct Maker {
    /// The index of the closure in the callables of the file.
    closure: usize,
    id: usize,
    params: usize,
    defaults: usize,
}

/// Whether the file can declare effects, or a constant that such a file names.
pub(super) fn declares(path: &str) -> bool {
    path.starts_with("crates/effects/src/") && !is_test_file(path)
}

/// The keys of the effects that `files` declare, by the id of the effect.
pub(super) fn listed(files: &[(String, String)]) -> Params {
    let codes: Vec<Code> = files.iter().filter_map(|(path, src)| read(path, src)).collect();
    let mut common = Texts::new();
    for (name, text) in codes.iter().flat_map(|code| &code.texts) {
        common.entry(name.clone()).and_modify(|seen| *seen = seen.take().filter(|seen| Some(seen) == text.as_ref())).or_insert_with(|| text.clone());
    }
    let mut found = Params::new();
    for code in codes.iter().filter(|code| contains(&code.m, b"EffectInfo")) {
        let all = callables(&code.m);
        let makers: Vec<Maker> = (0..all.len()).filter_map(|own| maker(&code.m, &all, own)).collect();
        let file = File::new(code.path, code.src);
        for (at, name, method) in calls_at(&code.m, 0, code.m.len()) {
            if method || !makers.iter().any(|maker| all[maker.closure].name == name) {
                continue;
            }
            let run = called(&file, &all, &name, at);
            let Some(maker) = makers.iter().find(|maker| run.contains(&maker.closure)) else { continue };
            let args = arguments(&code.m, at);
            let (Some(&id), Some(&params), Some(&defaults)) = (args.get(maker.id), args.get(maker.params), args.get(maker.defaults)) else {
                continue;
            };
            let Some(keys) = keys_of(code, &codes, &common, params, defaults) else { continue };
            for id in ids(code, &codes, &common, &all, id) {
                found.entry(id).or_insert_with(|| keys.clone());
            }
        }
    }
    found
}

fn read<'a>(path: &'a str, src: &'a str) -> Option<Code<'a>> {
    if !declares(path) || !src.contains("EffectInfo") && !src.contains("const ") {
        return None;
    }
    let m = mask(src);
    let known = constants(src, &m);
    let texts = constant_names(src, &m).into_iter().map(|name| (name.clone(), known.get(&name).cloned())).collect();
    Some(Code { path, src, m, texts })
}

fn maker(m: &[u8], all: &[Callable], closure: usize) -> Option<Maker> {
    let Callable { params, body, scope, .. } = &all[closure];
    scope.filter(|_| contains(&m[body.0..=body.1], b"EffectInfo"))?;
    let at = |name: &str| params.iter().position(|p| p == name);
    Some(Maker { closure, id: at("id")?, params: at("params")?, defaults: at("defaults")? })
}

/// The keys of the text and of the defaults, or `None` when one of them is not read whole.
fn keys_of(code: &Code, codes: &[Code], common: &Texts, params: Span, defaults: Span) -> Option<BTreeSet<String>> {
    let defaults = object(code.src.as_bytes(), &code.m, defaults, true).filter(|object| object.unread.is_none())?;
    let mut keys = listed_keys(&text(code, codes, common, params)?)?;
    keys.extend(defaults.fields.into_iter().map(|field| field.name));
    Some(keys)
}

/// The text of a literal or of a constant of this file or of the module that its path names.
fn text(code: &Code, codes: &[Code], common: &Texts, span: Span) -> Option<String> {
    let (from, to) = unborrowed(&code.m, span);
    let path = &code.src[from..to];
    if path.is_empty() || !path.bytes().all(|c| is_ident(c) || c == b':') {
        return text_of(code.src, &code.m, span, &HashMap::new(), 0);
    }
    let mut parts = path.rsplit("::");
    let name = parts.next()?;
    let known = match parts.next().filter(|module| !matches!(*module, "crate" | "super" | "self")) {
        Some(module) => {
            let of_module = |code: &&Code| code.path.strip_suffix(".rs").and_then(|path| path.rsplit('/').next()) == Some(module);
            let mut of_module = codes.iter().filter(of_module);
            let first = of_module.next()?;
            of_module.next().is_none().then(|| first.texts.get(name))?
        }
        None => code.texts.get(name).filter(|_| path == name).or_else(|| common.get(name)),
    };
    known?.clone()
}

/// The ids that `span` can stand for.
fn ids(code: &Code, codes: &[Code], common: &Texts, all: &[Callable], span: Span) -> Vec<String> {
    if let Some(id) = text(code, codes, common, span) {
        return vec![id];
    }
    let m = &code.m;
    let (from, to) = unborrowed(m, span);
    let name = Some(&code.src[from..to]).filter(|name| !name.is_empty() && name.bytes().all(is_ident));
    let Some(Source::Let((from, to))) = name.and_then(|name| source(m, all, name, from)) else { return vec![] };
    if !m[from..to].starts_with(b"match") {
        return vec![];
    }
    let Some(open) = m[from..to].iter().position(|&c| c == b'{').map(|at| from + at) else { return vec![] };
    let Some(close) = matching(m, open) else { return vec![] };
    let arm = |(from, to): Span| {
        let arrow = m[from..to].windows(2).position(|pair| pair == b"=>")?;
        text_of(code.src, m, (from + arrow + 2, to), &HashMap::new(), 0)
    };
    let arms = split_args(m, open + 1, close).into_iter().filter(|&(from, to)| skip_ws(m, from) < to);
    arms.map(arm).collect::<Option<Vec<_>>>().unwrap_or_default()
}

#[cfg(test)]
pub(super) mod tests {
    use super::listed;

    /// Effects as the catalog declares them.
    pub(crate) const CATALOG: &str = r#"
const WARP_DOC: &str = "{bend: % (50; `flat` at 0), style?: x|y}";
pub fn effect_catalog() -> Vec<EffectInfo> {
    let g = |id, label, menu, params, defaults| EffectInfo { id, label, menu, params, defaults, raster: false };
    let mut v = vec![
        g(EXTRUDE, "Extrude…", &["Effect"], "{depth: pt (50), perspective: % (the earlier form)} makes a solid; `position` names a preset", json!({"depth": 50.0, "cap": true})),
        g("distort.transform", "Transform…", MENU, "{moveH: pt}", json!({"moveH": 0.0})),
        g("made.up", "Made up…", MENU, "{size: pt}", made_up()),
        g("keyed", "Keyed…", MENU, "{size: pt}", json!({KEY: 1})),
        g(crate::blur::ID, "Blur…", MENU, crate::blur::DOC, json!({})),
        g(TWICE, "Twice…", MENU, "{}", json!({})),
    ];
    for (suffix, label) in WARP_STYLES {
        let id: &'static str = match suffix {
            "arc" => "warp.arc",
            _ => "warp.twist",
        };
        v.push(g(id, label, WARP, WARP_DOC, json!({"horizontal": 0.0})));
    }
    v
}
"#;

    #[test]
    fn an_effect_takes_the_keys_of_its_text_and_of_its_defaults() {
        let files = [
            ("crates/effects/src/catalog.rs", CATALOG),
            ("crates/effects/src/solids.rs", "pub const EXTRUDE: &str = \"threeD.extrude\";\nconst TWICE: &str = \"a\";\n"),
            ("crates/effects/src/blur.rs", "pub const ID: &str = \"blur\";\npub const DOC: &str = \"{radius: pt}\";\nconst TWICE: &str = \"b\";\n"),
            ("crates/effects/src/noise.rs", "pub const DOC: &str = \"{seed}\";\n"),
        ];
        let files = files.map(|(path, src)| (path.to_owned(), src.to_owned()));
        let mut found: Vec<(String, String)> =
            listed(&files).into_iter().map(|(id, keys)| (id, keys.into_iter().collect::<Vec<_>>().join(" "))).collect();
        found.sort();
        let expected = [
            ("blur", "radius"),
            ("distort.transform", "moveH"),
            ("threeD.extrude", "cap depth perspective"),
            ("warp.arc", "bend horizontal style"),
            ("warp.twist", "bend horizontal style"),
        ];
        assert_eq!(found, expected.map(|(id, keys)| (id.to_owned(), keys.to_owned())), "unread defaults and a constant with two values are left out");
    }

    /// Each call goes to the `g` that stands for the name there.
    #[test]
    fn a_closure_that_hides_another_one_takes_its_own_arguments() {
        let src = r#"
pub fn effect_catalog() -> Vec<EffectInfo> {
    let g = |id, label, params, defaults| EffectInfo { id, label, params, defaults };
    let first = g("first", "First…", "{size: pt}", json!({"cap": true}));
    {
        let g = |id, label, params, defaults| noted(id, label, params, defaults);
        g("noted", "Noted…", "{size: pt}", json!({}));
    }
    let outer = g("outer", "Outer…", "{depth: pt}", json!({}));
    let g = |defaults, params, label, id| EffectInfo { id, label, params, defaults };
    vec![first, outer, g(json!({"bend": 1}), "{radius: pt}", "Second…", "second")]
}
"#;
        let files = [("crates/effects/src/catalog.rs".to_owned(), src.to_owned())];
        let mut found: Vec<(String, String)> =
            listed(&files).into_iter().map(|(id, keys)| (id, keys.into_iter().collect::<Vec<_>>().join(" "))).collect();
        found.sort();
        assert_eq!(found, [("first", "cap size"), ("outer", "depth"), ("second", "bend radius")].map(|(id, keys)| (id.to_owned(), keys.to_owned())));
    }
}
