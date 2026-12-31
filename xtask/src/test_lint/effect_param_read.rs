//! The `effect-param-read` rule: a number or a switch of an effect read in another way than the effect reads it.
//!
//! A file can store a number of an effect as text, such as `"10 pt"`, and a switch as `1` or `0`. The effects
//! read both with `num`, `number`, `flag` and `copies` of `crates/doc/src/random_transform.rs`. Code that reads
//! such a value with `as_f64` or `as_bool` finds none, so it works with another number than the one that is
//! drawn.
//!
//! In the code that ships, the rule reports a value of `params`, `params.get(key)` or `params[key]`, that is
//!
//! - read with one of [`READS`], as in `params[key].as_f64()`, `params.get(key).and_then(Value::as_bool)` and
//!   `params.get(key)?.as_u64()?`;
//! - compared with `true` or `false`, as in `params[key] == true` and
//!   `params.get(key) == Some(&Value::Bool(true))`.
//!
//! `params` is the field of any value but a command ([`COMMANDS`]). In [`EFFECT_CRATES`] it is a local or a
//! parameter of that name too, and one with the name `p` counts as well. The functions in [`KEEPS`] keep such a
//! read.
//!
//! A local of any name that a `let` gives the result of one of [`MERGES`] holds those of an effect in every crate,
//! as in `let merged = merged_params(id, params);`. A local with the result of [`DRAWN`] holds the values that the
//! effect draws with, and a direct read of it is not reported until an assignment gives it another value. Each use
//! of a name is one of the binding in scope there.
//!
//! The rule does not follow another local of another name that holds the params, and it does not look into a list
//! or an object that a parameter holds.

use super::flow::{Span, arguments, callables, plain_let};
use super::loops::shipped;
use super::{File, Hit, Rule, block_close, contains, is_ident, matching, norm, shadow_binding, skip_ws, words};

/// The functions that return the parameters of an effect as they are stored.
const MERGES: &[&str] = &["merged_params", "upgrade_params"];

/// The function that returns the parameters of an effect as the numbers and switches that it draws with.
const DRAWN: &[&str] = &["drawn_params"];

/// The methods that read a number or a switch of one JSON type only.
const READS: &[&str] = &["as_f64", "as_i64", "as_u64", "as_bool"];

/// The methods that hand the value to a function, their last argument.
const HANDS_ON: &[&str] = &["and_then", "map", "is_some_and", "is_none_or", "map_or", "map_or_else"];

/// The crates where a local or a parameter with the name `params` or `p` holds those of an effect. In the others it
/// holds those of a command.
const EFFECT_CRATES: &[&str] = &["crates/doc/", "crates/effects/", "crates/eps/", "crates/eps-read/", "crates/svg/"];

/// What a command or a step of an action is called where its field `params` is read.
const COMMANDS: &[&str] = &["command", "step"];

/// Why the functions of the `.ai` reader keep theirs.
const READ_STYLE: &str = "the effects are those that the reader makes from an art style, with numbers and booleans";

/// Why the functions of the SVG reader keep theirs.
const READ_FILTER: &str = "the effects are those that the reader makes from a filter, with numbers";

/// The functions that keep a direct read: the file, the function and the reason.
const KEEPS: &[(&str, &str, &str)] = &[
    ("crates/doc/src/flare.rs", "point", "the parameters are those of a flare object, which is no effect"),
    ("crates/doc/src/scribble.rs", "turn_params", "it keeps a whole number whole, and reads any other value with `num`"),
    ("crates/effects/src/group.rs", "stored_precision", "a Pathfinder effect takes its precision from a number only"),
    ("crates/effects/src/member_images.rs", "images_named", "`name_own_images` makes the effect for one drawing"),
    ("crates/effects/src/member_images.rs", "place_of", "the same file makes the effect for one drawing"),
    ("crates/effects/src/revolve.rs", "validate_revolve_params", "it refuses a value of another type"),
    ("crates/effects/src/solids/environment.rs", "read", "a value that `validate` refuses, text too, draws as the default"),
    ("crates/eps-read/src/import/ai/brush.rs", "checks_effects", READ_STYLE),
    ("crates/eps-read/src/import/ai/brush.rs", "reshaping_work", READ_STYLE),
    ("crates/eps-read/src/import/ai/read/containers.rs", "reshapes_around_bounds", READ_STYLE),
    ("crates/eps-read/src/import/ai/read/containers.rs", "reshapes_paint", READ_STYLE),
    ("crates/eps-read/src/import/ai/read/ops.rs", "effect_lengths_in_range", READ_STYLE),
    ("crates/eps-read/src/import/ai/read/ops.rs", "effect_on_art", READ_STYLE),
    ("crates/eps-read/src/import/ai/read/ops.rs", "hide_copies", READ_STYLE),
    ("crates/eps-read/src/import/ai/read/ops.rs", "is_box_of", READ_STYLE),
    ("crates/eps-read/src/import/ai/read/ops.rs", "moves_of", READ_STYLE),
    ("crates/eps-read/src/import/ai/read/ops.rs", "styled", READ_STYLE),
    ("crates/eps-read/src/import/ai/read/ops.rs", "with_last_ridges", READ_STYLE),
    ("crates/eps-read/src/import/ai/style.rs", "still", READ_STYLE),
    ("crates/svg/src/import/fx.rs", "effects", READ_FILTER),
    ("crates/svg/src/import/fx.rs", "nearest_in_alpha_mask", READ_FILTER),
];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let keeps = |function: &str| KEEPS.iter().any(|&(path, name, _)| path == file.path && name == function);
    reads(file, module_cfgs)
        .into_iter()
        .filter(|read| !keeps(&read.function))
        .map(|read| {
            let note = format!("reads a parameter of an effect with `{}`, which leaves out a value that the effect draws with", read.how);
            file.hit(read.at, Rule::EffectParamRead, "", note)
        })
        .collect()
}

/// A direct read of a parameter.
struct Read {
    /// Where `params` or `p` is.
    at: usize,
    /// The function it is in, or no text outside of one.
    function: String,
    how: String,
}

/// The direct reads in the code of `file` that ships, those in [`KEEPS`] too.
fn reads(file: &File, module_cfgs: &[String]) -> Vec<Read> {
    let in_effect_crate = EFFECT_CRATES.iter().any(|dir| file.path.starts_with(dir));
    let names: &[&str] = if in_effect_crate { &["params", "p"] } else { &["params"] };
    if !names.iter().chain(MERGES).any(|name| contains(&file.m, name.as_bytes())) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let (merged, drawn) = (locals_of(m, MERGES), locals_of(m, DRAWN));
    let is_field = |at: usize| m[..at].trim_ascii_end().ends_with(b".");
    let is_drawn = |at: usize, name: &str| {
        !is_field(at) && drawn.iter().any(|local| local.name == name && local.is_bound_at(m, at) && !local.is_replaced_before(m, at, DRAWN))
    };
    let mut uses: Vec<(usize, usize)> = names
        .iter()
        .flat_map(|name| words(m, name.as_bytes(), 0, m.len()).into_iter().map(move |at| (at, *name)))
        .filter(|&(at, name)| is_of_effect(m, at, name, in_effect_crate) && !is_drawn(at, name))
        .map(|(at, name)| (at, at + name.len()))
        .collect();
    for local in &merged {
        let (from, to) = local.scope;
        let is_read = |at: usize| value_end(m, at + local.name.len()).is_some_and(|end| how_read(m, end).is_some());
        // The binding is looked up last, since that reads the whole file.
        let own = words(m, local.name.as_bytes(), from, to).into_iter().filter(|&at| !is_field(at) && is_read(at) && local.is_bound_at(m, at));
        uses.extend(own.map(|at| (at, at + local.name.len())));
    }
    uses.sort_unstable();
    uses.dedup();
    let found: Vec<(usize, String)> = uses.into_iter().filter_map(|(at, end)| Some((at, how_read(m, value_end(m, end)?)?))).collect();
    if found.is_empty() {
        return vec![];
    }
    let functions = callables(m);
    let around = |at: usize| functions.iter().filter(|c| c.scope.is_none() && c.body.0 < at && at < c.body.1).max_by_key(|c| c.body.0);
    found.into_iter().map(|(at, how)| Read { at, function: around(at).map(|c| c.name.clone()).unwrap_or_default(), how }).collect()
}

/// A local that a `let` gives the result of a function.
struct Local {
    name: String,
    /// Where its `let` is.
    at: usize,
    /// The part of its block after the `let`.
    scope: Span,
}

impl Local {
    /// Whether its name at `at` is this local, and not a later binding of the name.
    fn is_bound_at(&self, m: &[u8], at: usize) -> bool {
        self.scope.0 < at && at < self.scope.1 && shadow_binding(m, &self.name, at) == Some(self.at)
    }

    /// Whether an assignment before `at` puts another value in this local than the result of one of `functions`.
    fn is_replaced_before(&self, m: &[u8], at: usize, functions: &[&str]) -> bool {
        let last_word = |text: &[u8]| {
            let text = text.trim_ascii_end();
            String::from_utf8_lossy(&text[text.iter().rposition(|&c| !is_ident(c)).map_or(0, |at| at + 1)..]).into_owned()
        };
        words(m, self.name.as_bytes(), self.scope.0, at).into_iter().any(|word| {
            let equals = skip_ws(m, word + self.name.len());
            let is_assigned = m.get(equals) == Some(&b'=') && !matches!(m.get(equals + 1), Some(b'=' | b'>'));
            if !is_assigned || m[..word].trim_ascii_end().ends_with(b".") || matches!(last_word(&m[..word]).as_str(), "let" | "mut") {
                return false;
            }
            let value = &m[equals + 1..];
            let call = value.iter().position(|&c| matches!(c, b'(' | b';')).map_or(value, |end| &value[..end]);
            !functions.contains(&last_word(call).as_str()) && self.is_bound_at(m, word)
        })
    }
}

/// The locals whose whole value is a call of one of `functions`.
fn locals_of(m: &[u8], functions: &[&str]) -> Vec<Local> {
    if !functions.iter().any(|name| contains(m, name.as_bytes())) {
        return vec![];
    }
    let calls = |(from, to): Span| {
        let open = m[from..to].iter().position(|&c| c == b'(')? + from;
        let path = m[from..open].trim_ascii_end();
        let name = &path[path.iter().rposition(|&c| !is_ident(c)).map_or(0, |at| at + 1)..];
        let is_whole = matching(m, open).is_some_and(|close| m[close + 1..to].trim_ascii().is_empty());
        (is_whole && functions.iter().any(|function| function.as_bytes() == name)).then_some(())
    };
    words(m, b"let", 0, m.len())
        .into_iter()
        .filter_map(|at| {
            let (name, value) = plain_let(m, at)?;
            calls(value)?;
            Some(Local { name, at, scope: (value.1, block_close(m, at)) })
        })
        .collect()
}

/// Whether `word`, `params` or `p`, at `at` can hold the parameters of an effect. A field `p` holds a point.
fn is_of_effect(m: &[u8], at: usize, word: &str, in_effect_crate: bool) -> bool {
    let Some(owner) = m[..at].trim_ascii_end().strip_suffix(b".") else { return in_effect_crate };
    let owner = owner.trim_ascii_end();
    let name = &owner[owner.len() - owner.iter().rev().take_while(|&&c| is_ident(c)).count()..];
    word == "params" && !COMMANDS.iter().any(|command| command.as_bytes() == name)
}

/// The end of the `[key]` or `.get(key)` after `end`.
fn value_end(m: &[u8], end: usize) -> Option<usize> {
    let at = skip_ws(m, end);
    let open = match m.get(at)? {
        b'[' => at,
        b'.' => {
            let name = skip_ws(m, at + 1);
            if word_at(m, name) != "get" {
                return None;
            }
            skip_ws(m, name + "get".len())
        }
        _ => return None,
    };
    matching(m, open).map(|close| close + 1)
}

/// How the value that ends at `end` is read as a number or a switch, when it is by one of [`READS`] or by a
/// comparison with a boolean.
fn how_read(m: &[u8], mut end: usize) -> Option<String> {
    loop {
        let at = skip_ws(m, end);
        match m.get(at)? {
            b'?' => end = at + 1,
            b'=' | b'!' if m.get(at + 1) == Some(&b'=') => {
                let operator = if m[at] == b'=' { "==" } else { "!=" };
                return compared_switch(m, skip_ws(m, at + 2)).map(|value| format!("{operator} {value}"));
            }
            b'.' => {
                let name = skip_ws(m, at + 1);
                let method = word_at(m, name);
                if READS.contains(&method) {
                    return Some(method.to_owned());
                }
                if HANDS_ON.contains(&method) {
                    let &(from, to) = arguments(m, name).last()?;
                    return read_by(&norm(&m[from..to])).map(str::to_owned);
                }
                if method != "filter" {
                    return None;
                }
                end = matching(m, skip_ws(m, name + method.len()))? + 1;
            }
            _ => return None,
        }
    }
}

/// The one of [`READS`] that `function`, a path such as `Value::as_f64` or a closure such as `|v|v.as_f64()`, calls
/// on its argument first.
fn read_by(function: &str) -> Option<&'static str> {
    let body = function.strip_prefix('|').and_then(|closure| closure.split_once('|')).and_then(|(value, body)| body.strip_prefix(value));
    READS.iter().copied().find(|read| match body.and_then(|body| body.strip_prefix('.')) {
        Some(call) => call.strip_prefix(read).is_some_and(|rest| rest.starts_with('(')),
        None => function.strip_suffix(read).is_some_and(|path| path.ends_with("::") && !path.contains('(')),
    })
}

/// The boolean at `at`: `true`, `false`, or one of them in `Some(&Value::Bool(…))`.
fn compared_switch(m: &[u8], at: usize) -> Option<&'static str> {
    let word = word_at(m, at);
    let value = if word == "Some" {
        let open = skip_ws(m, at + word.len());
        let inner = norm(m.get(open..=matching(m, open)?)?);
        let (path, value) = inner.strip_prefix("(&")?.split_once('(')?;
        if !path.ends_with("Value::Bool") {
            return None;
        }
        value.trim_end_matches(')').to_owned()
    } else {
        word.to_owned()
    };
    ["true", "false"].into_iter().find(|switch| *switch == value)
}

/// The word that starts at `at`.
fn word_at(m: &[u8], at: usize) -> &str {
    let rest = m.get(at..).unwrap_or_default();
    std::str::from_utf8(&rest[..rest.iter().take_while(|&&c| is_ident(c)).count()]).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::{File, Hit, KEEPS, reads};

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "effect-param-read").collect()
    }

    /// The number of hits of a function with `body` in a file of `dir`.
    fn count_in(dir: &str, body: &str) -> usize {
        hits_in(&format!("{dir}/src/a.rs"), &format!("fn f(e: &Effect, params: &Value) {{\n    {body}\n}}\n")).len()
    }

    #[test]
    fn a_number_or_a_switch_read_by_its_type_is_reported() {
        for body in [
            "let n = e.params[\"copies\"].as_f64().unwrap_or(0.0);",
            "let n = e.params.get(\"copies\").and_then(Value::as_u64);",
            "let n = e.params.get(\"copies\").and_then(|v| v.as_i64());",
            "let n = e.params.get(key)?.as_f64()?;",
            "let n = e.params\n        .get(KEY)\n        .filter(|v| !v.is_null())\n        .and_then(serde_json::Value::as_f64);",
            "let on = e.params.get(\"objects\").is_some_and(|v| v.as_bool() == Some(true));",
            "let on = e.params.get(\"objects\").map_or(true, |v| v.as_bool().unwrap_or(true));",
            "let on = e.params[\"strokes\"] == true;",
            "let on = e.params[\"objects\"] != false;",
            "let on = e.params.get(ON_ART) == Some(&Value::Bool(true));",
            "let on = n.appearance.effects[0].params[\"objects\"].as_bool();",
        ] {
            assert_eq!(count_in("crates/engine", body), 1, "{body}");
        }
    }

    #[test]
    fn a_shared_reader_and_a_value_of_another_kind_are_not_reported() {
        for body in [
            "let n = num(&e.params, \"copies\", 0.0);",
            "let on = flag(&e.params, \"objects\", true) == true;",
            "let name = e.params.get(\"name\").and_then(Value::as_str);",
            "let white = e.params.get(\"background\").and_then(|b| b.as_str()).is_some_and(|b| b == \"white\");",
            "let x = e.params.get(\"origin\").and_then(|o| o.get(0)).and_then(Value::as_f64);",
            "let same = e.params[\"color\"] == other.params[\"color\"];",
            "let same = e.params.get(\"mode\") == Some(&mode);",
            "e.params[\"objects\"] = true.into();",
            "// e.params[\"copies\"].as_f64()",
        ] {
            assert_eq!(count_in("crates/engine", body), 0, "{body}");
        }
    }

    /// A helper that takes the parameters as `p` is reported in the crates of the effects.
    #[test]
    fn a_read_of_p_is_reported_where_it_holds_an_effects_params() {
        for (read, hits) in [
            ("p.get(key)?.as_f64()", 1),
            ("p[\"strokes\"].as_bool()", 1),
            ("p.get(key).and_then(Value::as_bool)", 1),
            ("anchor.p.get(key)?.as_f64()", 0),
            ("p.get(\"mode\")?.as_str()", 0),
            ("up.get(key)?.as_f64()", 0),
        ] {
            assert_eq!(count_in("crates/eps", &format!("let v = {read};")), hits, "{read}");
            assert_eq!(count_in("crates/engine", &format!("let v = {read};")), 0, "{read}: the parameters of a command");
        }
    }

    /// A local that holds the merged parameters of an effect is reported whatever its name is, and in every crate.
    #[test]
    fn a_read_of_merged_params_is_reported_under_any_name() {
        for (body, hits) in [
            ("let merged = effects::merged_params(&e.id, &e.params);\n    let on = merged.get(ink_keys(ink).1).and_then(Value::as_bool);", 1),
            ("let mut now: Value = upgrade_params(id, given);\n    let n = now[\"radius\"].as_f64();", 1),
            ("let params = merged_params(id, given);\n    let n = params[\"radius\"].as_f64();", 1),
            ("let drawn = drawn_params(id, given);\n    let n = drawn[\"radius\"].as_f64();", 0),
            ("let render = merged_params(id, given)[\"render\"].clone();\n    let n = render[\"resolution\"].as_f64();", 0),
            ("let merged = merged_params(id, given);\n    let n = num(&merged, \"radius\", 5.0) + of.merged[\"radius\"].as_f64();", 0),
            ("if own {\n        let values = merged_params(id, given);\n    }\n    let n = values[\"radius\"].as_f64();", 0),
        ] {
            assert_eq!(["crates/ui-egui", "crates/effects"].map(|dir| count_in(dir, body)), [hits; 2], "{body}");
        }
    }

    /// A read is one of the binding in scope: a later `let`, a closure parameter or a pattern of the same name holds
    /// another value, and the merged local counts again after their block.
    #[test]
    fn a_read_belongs_to_the_binding_in_scope() {
        for (body, hits) in [
            ("let values = merged_params(id, given);\n    let values = drawn_params(id, &values);\n    let n = values[\"radius\"].as_f64();", 0),
            ("let params = merged_params(id, given);\n    let params = drawn_params(id, &params);\n    let n = params[\"radius\"].as_f64();", 0),
            ("let values = drawn_params(id, given);\n    let values = merged_params(id, &values);\n    let n = values[\"radius\"].as_f64();", 1),
            ("let values = merged_params(id, given);\n    let values = values[\"radius\"].as_f64();", 1),
            ("let values = merged_params(id, given);\n    let n = all.iter().map(|values| values[\"radius\"].as_f64());", 0),
            ("let values = merged_params(id, given);\n    if let Some(values) = other {\n        values[\"radius\"].as_f64();\n    }", 0),
            (
                "let values = merged_params(id, given);\n    {\n        let values = drawn_params(id, given);\n        values[\"radius\"].as_f64();\n    }\n    let n = values[\"radius\"].as_f64();",
                1,
            ),
        ] {
            assert_eq!(["crates/ui-egui", "crates/effects"].map(|dir| count_in(dir, body)), [hits; 2], "{body}");
        }
    }

    /// An assignment of another value ends the exemption of a local with the drawn values. One to a field, to
    /// another binding or of drawn values does not, and neither does a comparison.
    #[test]
    fn a_read_after_an_assignment_of_stored_values_is_reported() {
        for (between, hits) in [
            ("params = merged_params(id, given);", 1),
            ("params = given.clone();", 1),
            ("params = vectorcraft_effects::drawn_params(id, given);", 0),
            ("other.params = merged_params(id, given);", 0),
            ("let same = params == other;", 0),
            ("params[\"radius\"] = json!(3.0);", 0),
            ("{\n        let mut params = given;\n        params = merged_params(id, given);\n    }", 0),
        ] {
            let body = format!("let mut params = drawn_params(id, given);\n    {between}\n    let radius = params[\"radius\"].as_f64();");
            assert_eq!(count_in("crates/effects", &body), hits, "{between}");
        }
    }

    /// A command has parameters too. Its own checks refuse a value of another type.
    #[test]
    fn the_params_of_a_command_are_not_reported() {
        for body in ["let on = command.params[\"toggle\"] == true;", "let id = step.params.get(\"id\").and_then(Value::as_u64);"] {
            assert_eq!(count_in("crates/ui-egui", body), 0, "{body}");
        }
        let local = "let n = params.get(\"id\").and_then(Value::as_u64);";
        assert_eq!([count_in("crates/engine", local), count_in("crates/effects", local)], [0, 1]);
    }

    #[test]
    fn a_test_is_not_reported_and_an_allow_takes_a_reason() {
        let src = "fn f(e: &Effect) -> bool {\n    e.params[\"strokes\"] == true\n}\n";
        assert_eq!(hits_in("crates/engine/src/tests.rs", src).len(), 0, "a test file");
        assert_eq!(hits_in("crates/engine/src/a.rs", &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")).len(), 0, "a test module");
        let found = hits_in("crates/engine/src/a.rs", src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("effect-param-read") && failed.contains("random_transform"), "{failed}");
        let allowed = src.replace("    e.params", "    // test-lint: allow effect-param-read the caller made the effect\n    e.params");
        assert_ne!(allowed, src);
        assert_eq!(hits_in("crates/engine/src/a.rs", &allowed).len(), 0);
    }

    /// Only the function in the table keeps its read, and each one still has it.
    #[test]
    fn the_functions_in_the_table_keep_their_reads() {
        let src =
            "fn turn_params(params: &Value) {\n    params[\"angle\"].as_i64();\n}\nfn other(params: &Value) {\n    params[\"angle\"].as_i64();\n}\n";
        assert_eq!(hits_in("crates/doc/src/scribble.rs", src).iter().map(|h| h.line).collect::<Vec<_>>(), [5]);
        assert_eq!(hits_in("crates/doc/src/twist.rs", src).iter().map(|h| h.line).collect::<Vec<_>>(), [2, 5]);
        for &(path, function, _) in KEEPS {
            let text = std::fs::read_to_string(crate::root().join(path)).unwrap();
            let has_read = reads(&File::new(path, &text), &[]).iter().any(|read| read.function == function);
            assert!(has_read, "`{function}` of {path} has no such read: take it off the table");
        }
    }
}
