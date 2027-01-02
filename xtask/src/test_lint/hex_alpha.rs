//! The `hex-alpha` rule: a hex color from outside that loses its alpha part without an error.
//!
//! `Color::from_hex` reads `#ff000080` as `#ff0000`. A command param or a dialog field that goes through it then gives
//! an opaque color, and nothing says that the alpha was dropped. `vectorcraft_color::value::hex_with_alpha` tells such
//! a text, so the code can refuse it. `Srgba::from_hex` keeps the alpha, but the colors of a document have none, so it
//! is dropped when the color is stored.
//!
//! In the code of [`READERS`] that ships, the rule reports a `Color::from_hex` or `Srgba::from_hex` of
//!
//! - the text of a JSON value: `v.as_str()`, `params["color"].as_str()`, `Value::as_str` or a `Value::String(s)` pattern,
//! - the text of a dialog field: `fields.text("color")` or a `FieldValue::Text(s)` pattern, or
//! - a param that a reader of [`PARAMS`] gives.
//!
//! It follows the text through locals, closures and the parameters of functions in the file. It follows no method
//! parameters because it reads only calls to functions and named closures. A text passes when the function asks
//! `hex_with_alpha` about the same local or the same input and key. A parameter passes when every caller checks its text.
//! The check uses the local's name, so one `s` can cover another `s` in the same function.
//! `Color::from_hex(s).is_none()` passes too. Indexed reads count when they start with `p`, `params` or `args`.
//! The rule skips the app's own indexed answers and cannot trace text across files or through struct fields.
//! The rule does not read what the code does with the result of `hex_with_alpha`.
//! It does not read what a closure in `map` returns.

use super::flow::{Callable, Source, Span, arguments, binding, callables, calls_of, path_start, receiver, unborrowed};
use super::loops::shipped;
use super::{
    File, Hit, Rule, calls_at, contains, enclosing_open, is_ident, let_pattern_end, literals_in, loop_body, matching, name_scopes, norm,
    pattern_binds, skip_ws, split_args, words,
};

/// Where the code reads what users, scripts and plug-ins give.
const READERS: [&str; 7] = [
    "crates/addons/src/",
    "crates/engine/src/cmd",
    "crates/plugins/src/",
    "crates/script/src/",
    "crates/tools/src/",
    "crates/ui-dialogs/src/",
    "crates/ui-egui/src/",
];

/// The functions that give the text of a param.
const PARAMS: [&str; 4] = ["opt_text", "str_param", "text_param", "trimmed_param"];

/// The methods that take the `Option` of `Value::as_str`. `String::as_str` gives a text that has none of them.
const OPTIONS: [&str; 12] = [
    "and_then",
    "expect",
    "filter",
    "is_some_and",
    "map",
    "map_or",
    "ok_or",
    "ok_or_else",
    "unwrap",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
];

/// The patterns that take the text of a JSON value or of a dialog field.
const PATTERNS: [&[u8]; 2] = [b"Value::String", b"FieldValue::Text"];

/// How many locals and parameters a text is followed through.
const STEPS: usize = 6;

/// The color reads in the shipped code of `file` that lose an alpha part from outside. `module_cfgs` are
/// the predicates that its module inherits.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !READERS.iter().any(|start| file.path.starts_with(start)) || !contains(&file.m, b"from_hex") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let reads: Vec<usize> = words(m, b"from_hex", 0, m.len()).into_iter().filter(|&at| reads_color(m, at)).collect();
    if reads.is_empty() {
        return vec![];
    }
    let code = Code { file, m, all: callables(m) };
    let dropped = reads.into_iter().filter(|&at| code.is_outside(at));
    dropped.map(|at| file.hit(at, Rule::HexAlpha, "", "a hex color with an alpha part loses it here".to_owned())).collect()
}

/// Whether the `from_hex` at `at` is the one of a color, and its answer is more than whether the text is none.
fn reads_color(m: &[u8], at: usize) -> bool {
    let path = &m[path_start(m, at)..at];
    let open = skip_ws(m, at + "from_hex".len());
    let after = matching(m, open).filter(|_| m[open] == b'(').map(|close| skip_ws(m, close + 1));
    let only_none = after.is_some_and(|after| m[after..].starts_with(b".is_none()"));
    (path.ends_with(b"Color::") || path.ends_with(b"Srgba::")) && !only_none
}

/// The shipped code of a file, with its functions and named closures.
struct Code<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    all: Vec<Callable>,
}

impl Code<'_> {
    /// Whether the text `span`, used at `pos`, has a check: `hex_with_alpha` is in the expression itself, or the
    /// function around it asks `hex_with_alpha` about the same text.
    fn checked(&self, span: Span, pos: usize) -> bool {
        let m = self.m;
        if !words(m, b"hex_with_alpha", span.0, span.1).is_empty() {
            return true;
        }
        let around = self.all.iter().filter(|c| c.scope.is_none() && c.body.0 <= pos && pos <= c.body.1).max_by_key(|c| c.body.0);
        let Some(around) = around else { return false };
        words(m, b"hex_with_alpha", around.body.0, around.body.1).into_iter().any(|at| {
            let asked = match arguments(m, at)[..] {
                [text] => Some(text),
                _ => self.taker(at),
            };
            asked.is_some_and(|asked| self.subject(asked) == self.subject(span))
        })
    }

    /// The value before conversion or trimming, with the input and key of a keyed read.
    fn subject(&self, span: Span) -> (String, Vec<Vec<u8>>) {
        let m = self.m;
        let (from, to) = unborrowed(m, span);
        let Some(delimiter) = m[from..to].iter().position(|&c| matches!(c, b'(' | b'[')) else {
            return (norm(&m[from..to]).trim_start_matches('*').trim_end_matches('?').to_owned(), vec![]);
        };
        let open = from + delimiter;
        let head = norm(&m[from..open]);
        let param = PARAMS.contains(&head.rsplit("::").next().unwrap_or_default());
        let end = subject_end(&m[..to], open, param);
        let keys = literals_in(self.file.src, m, from, end);
        let value = if param || m[open] == b'[' || head.ends_with(".get") || !keys.is_empty() {
            norm(&m[from..end])
        } else {
            head.rsplit_once('.').map_or(head.as_str(), |(value, _)| value).to_owned()
        };
        (value.trim_start_matches('*').to_owned(), keys)
    }

    /// What the method that takes the function at `at` is called on: `text` in `text.and_then(Color::from_hex)`.
    fn taker(&self, at: usize) -> Option<Span> {
        let open = enclosing_open(self.m, at).filter(|&open| self.m[open] == b'(')?;
        let method = self.m[..open].iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
        Some(receiver(self.m, method)).filter(|on| on.0 < on.1)
    }

    /// Whether the `from_hex` at `at` reads a text from outside that has no check: its argument, or what the method that
    /// takes it as a function is called on (`text.and_then(Color::from_hex)`).
    fn is_outside(&self, at: usize) -> bool {
        match arguments(self.m, at)[..] {
            [text] => self.text(text, at, STEPS, false),
            _ => self.given_to(path_start(self.m, at), STEPS),
        }
    }

    /// Whether the function at `at` is an argument of a method called on a text from outside that has no check.
    fn given_to(&self, at: usize, steps: usize) -> bool {
        self.taker(at).is_some_and(|on| self.text(on, on.0, steps, true))
    }

    /// Whether the expression `span`, used at `pos`, is a text from outside that has no check. `some`: the code around
    /// it takes an `Option`.
    fn text(&self, span: Span, pos: usize, steps: usize, some: bool) -> bool {
        let m = self.m;
        if self.checked(span, pos) {
            return false;
        }
        if direct(m, span, some) {
            return true;
        }
        let (from, to) = unborrowed(m, span);
        let from = if m.get(from) == Some(&b'*') { from + 1 } else { from };
        let end = from + m[from..to.max(from)].iter().take_while(|&&c| is_ident(c)).count();
        let tail = norm(m.get(end..to).unwrap_or_default());
        let taken = after_option(&tail);
        let whole = end > from && matches!(taken.unwrap_or(&tail), "" | ".trim()" | ".as_str()");
        // `s?` and `s.unwrap()` take the `Option` that the local holds.
        let some = some || taken.is_some();
        let name = String::from_utf8_lossy(&m[from..end]);
        let bound = if whole && steps > 0 { binding(m, &self.all, &name, pos) } else { None };
        match bound {
            Some((_, Some(Source::Let(value)))) => self.text(value, value.0, steps - 1, some),
            Some((_, Some(Source::Param(callee, index)))) => self.passed(callee, index, steps - 1, some),
            Some((at, None)) => self.in_pattern(name.as_bytes(), at, steps - 1),
            None => false,
        }
    }

    /// Whether a call in the file gives the parameter `index` of `callee` a text from outside that has no check.
    /// `some`: `callee` takes an `Option` there.
    fn passed(&self, callee: usize, index: usize, steps: usize, some: bool) -> bool {
        calls_of(self.file, &self.all, callee).into_iter().any(|(call, given)| {
            // The masked source of the file has the tests too, which `self.m` leaves out.
            let ships = self.m[call..].starts_with(&self.file.m[call..=call]);
            ships && given.get(index).is_some_and(|&text| self.text(text, call, steps, some))
        })
    }

    /// Whether the pattern that binds `name` at `bound` takes a text from outside. `bound` is a `let`, the end of the
    /// pattern of a `match` arm, or the parameters of a closure without a name.
    fn in_pattern(&self, name: &[u8], bound: usize, steps: usize) -> bool {
        let m = self.m;
        if m[bound..].starts_with(b"|") {
            return self.given_to(bound, steps);
        }
        let is_let = m[bound..].starts_with(b"let") && !m.get(bound + "let".len()).copied().is_some_and(is_ident);
        let ((from, end), value) = if is_let {
            let equals = let_pattern_end(m, bound + "let".len());
            if m.get(equals) != Some(&b'=') {
                return false;
            }
            ((bound, equals), (equals + 1, value_end(m, equals + 1)))
        } else if let Some(pattern) = match_pattern(m, bound) {
            pattern
        } else {
            return false;
        };
        let takes = |at: usize| {
            let head = m[..at].trim_ascii_end().strip_suffix(b"(").map(<[u8]>::trim_ascii_end);
            head.is_some_and(|head| PATTERNS.iter().any(|pattern| head.ends_with(pattern)))
        };
        if words(m, name, from, end).into_iter().any(takes) {
            return true;
        }
        let some = words(m, b"Some", from, end).into_iter().any(|at| {
            let open = skip_ws(m, at + "Some".len());
            m.get(open) == Some(&b'(') && matching(m, open).is_some_and(|close| close <= end && pattern_binds(m, name, open + 1, close))
        });
        (is_let || some) && self.text(value, value.0, steps, some)
    }
}

/// The code after the `?`, the `.unwrap()` or the like at the start of `tail`, which takes the value out of an
/// `Option`.
fn after_option(tail: &str) -> Option<&str> {
    let plain = ["?", ".unwrap()", ".unwrap_or_default()"].iter().find_map(|taker| tail.strip_prefix(*taker));
    plain.or_else(|| {
        let message = tail.strip_prefix(".expect").filter(|rest| rest.starts_with('('))?;
        Some(&message[matching(message.as_bytes(), 0)? + 1..])
    })
}

/// The arm pattern ending at `bound` and the expression its `match` asks about.
fn match_pattern(m: &[u8], bound: usize) -> Option<(Span, Span)> {
    let block = enclosing_open(m, bound).filter(|&open| m[open] == b'{')?;
    let binders = name_scopes::binders(m);
    let arm = binders.arms().iter().find(|arm| arm.owner.is_some_and(|(open, _)| open == block) && arm.start <= bound && bound <= arm.arrow)?;
    let at = words(m, b"match", 0, block)
        .into_iter()
        .rev()
        .find(|&at| !m[..at].ends_with(b"r#") && loop_body(m, at + "match".len()).is_some_and(|(open, _)| open == block))?;
    Some(((arm.start, bound), (at + "match".len(), block)))
}

/// The end of the indexed value or the call arguments through the key.
fn subject_end(m: &[u8], open: usize, param: bool) -> usize {
    let Some(close) = matching(m, open) else { return m.len() };
    if m[open] == b'[' {
        let mut end = close + 1;
        let mut next = skip_ws(m, end);
        while m.get(next) == Some(&b'[') {
            let Some(close) = matching(m, next) else { break };
            end = close + 1;
            next = skip_ws(m, end);
        }
        return end;
    }
    if param {
        return split_args(m, open + 1, close).get(1).map_or(close, |&(_, end)| end);
    }
    let args = m[..close].trim_ascii_end();
    args.strip_suffix(b",").unwrap_or(args).len()
}

/// Where the value of a `let` with a pattern ends: before the block of an `if let`, an `else`, an `&&` or the `;`.
fn value_end(m: &[u8], from: usize) -> usize {
    let mut at = from;
    while at < m.len() {
        let rest = &m[at..];
        let other = rest.starts_with(b"else") && !is_ident(m[at - 1]) && !rest.get("else".len()).copied().is_some_and(is_ident);
        if matches!(m[at], b'{' | b'}' | b';') || rest.starts_with(b"&&") || other {
            return at;
        }
        at = if matches!(m[at], b'(' | b'[') { matching(m, at).map_or(m.len(), |close| close + 1) } else { at + 1 };
    }
    m.len()
}

/// Whether the expression `span` itself reads the text of a JSON value, a dialog field or a param: not in an argument
/// of another call, and not in what a `match` or an `if` asks. `some`: the code around the expression takes an
/// `Option`, so an `as_str` at its end is the one of a JSON value.
fn direct(m: &[u8], span: Span, some: bool) -> bool {
    let (from, to) = unborrowed(m, span);
    if [&b"match"[..], b"if"].iter().any(|word| m[from..to].starts_with(word) && !m.get(from + word.len()).copied().is_some_and(is_ident)) {
        return false;
    }
    let is_own = |at: usize| enclosing_open(m, at).is_none_or(|open| open < from);
    let by_path = words(m, b"as_str", from, to).into_iter().any(|at| m[..at].ends_with(b"Value::") && enclosing_open(m, at).is_some_and(is_own));
    by_path
        || calls_at(m, from, to).into_iter().filter(|&(at, ..)| is_own(at)).any(|(at, name, method)| match (name.as_str(), method) {
            ("as_str", true) => {
                let last = || matching(m, skip_ws(m, at + name.len())).is_some_and(|close| close + 1 == to);
                (some && last() || takes_option(m, at + name.len())) && outside_receiver(m, at)
            }
            ("text", true) => arguments(m, at).first().is_some_and(|&(from, _)| m[skip_ws(m, from)] == b'"'),
            (name, false) => PARAMS.contains(&name),
            _ => false,
        })
}

/// Indexed reads count when their root is a command's params.
fn outside_receiver(m: &[u8], at: usize) -> bool {
    let (_, mut end) = receiver(m, at);
    if !m[..end].ends_with(b"]") {
        return true;
    }
    while m[..end].ends_with(b"]") {
        let Some(open) = enclosing_open(m, end - 1) else { return false };
        end = m[..open].trim_ascii_end().len();
    }
    let (start, end) = receiver(m, end);
    matches!(&m[start..end], b"p" | b"params" | b"args")
}

/// Whether the code after the `()` at `open` takes an `Option`: a `?` or a method of [`OPTIONS`].
fn takes_option(m: &[u8], open: usize) -> bool {
    let Some(close) = matching(m, skip_ws(m, open)) else { return false };
    let next = skip_ws(m, close + 1);
    let method = skip_ws(m, next + 1);
    let end = method + m.get(method..).unwrap_or_default().iter().take_while(|&&c| is_ident(c)).count();
    m.get(next) == Some(&b'?') || m.get(next) == Some(&b'.') && OPTIONS.iter().any(|option| &m[method..end] == option.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Hit, finish, lint_file};

    const DIALOG: &str = "crates/ui-dialogs/src/duotone.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "hex-alpha").collect()
    }

    fn in_function(body: &str) -> usize {
        hits_in(DIALOG, &format!("fn color(p: &Value, fields: &Fields) -> Option<Color> {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_hex_color_from_outside_is_reported() {
        for body in [
            "Color::from_hex(p.get(\"color\")?.as_str()?)",
            "Color::from_hex(p.as_str().unwrap())",
            "Color::from_hex(p.as_str().expect(\"a color\"))",
            "Color::from_hex(params[\"color\"].as_str()?)",
            "Color::from_hex(args[\"palette\"] [\"color\"].as_str()?)",
            "vectorcraft_color::Color::from_hex(p.get(\"color\").and_then(Value::as_str).unwrap_or_default())",
            "p.get(\"color\").and_then(Value::as_str).and_then(Color::from_hex)",
            "p.as_str().and_then(|s| Color::from_hex(s))",
            "let hex = p.get(\"color\").and_then(Value::as_str);\nhex.and_then(Color::from_hex)",
            "let hex = p.as_str();\nhex.and_then(|hex| Color::from_hex(hex.trim()))",
            "let s = p.as_str()?.trim();\nColor::from_hex(s)",
            // The use takes the `Option` out of the local.
            "let s = p.as_str();\nColor::from_hex(s?)",
            "let s = p.as_str();\nColor::from_hex(s.unwrap())",
            "let s = p.as_str();\nColor::from_hex(s.expect(name(\"a color\")).trim())",
            "let s = p.as_str();\nColor::from_hex(s.unwrap_or_default())",
            "let pick = |s: Option<&str>| Color::from_hex(s?);\npick(p.as_str())",
            "match p.as_str() { Some(s) => Color::from_hex(s), None => None }",
            "let raw = p.as_str();\nmatch raw { None => None, Some (s) if ready() => Color::from_hex(s), _ => None }",
            "match p {\n    Value::Null => None,\n    Value::String(s) => Color::from_hex(s),\n    _ => None,\n}",
            "match fields.get(\"color\") {\n    Some(FieldValue::Text(s) | FieldValue::Json(Value::String(s))) => Color::from_hex(s),\n    _ => None,\n}",
            "if let Some(hex) = fields.text(\"hex\").map(str::to_owned) {\n    return Color::from_hex(&hex);\n}\nNone",
            "if let Some(hex) = p.as_str() {\n    return Color::from_hex(hex);\n}\nNone",
            "let raw = p.as_str();\nif let Some(s) = raw {\n    return Color::from_hex(s);\n}\nNone",
            "if let Some(s) = p.as_str()\n    && let Some(c) = Color::from_hex(s)\n{\n    return Some(c);\n}\nNone",
            "if let Value::String(s) = p && ready() && Color::from_hex(s).is_some() {\n    return Some(Color::BLACK);\n}\nNone",
            "let Value::String(s) = p else { return None };\nColor::from_hex(s)",
            "let text = str_param(p, \"color\")?;\nSrgba::from_hex(text).map(opaque)",
            // A check of another text.
            "let (fill, stroke) = (p, p);\nlet fill = fill.as_str()?;\nlet stroke = stroke.as_str()?;\nif hex_with_alpha(fill) {\n    return None;\n}\nmix(Color::from_hex(fill)?, Color::from_hex(stroke)?)",
            "if p.get(\"fill\").and_then(Value::as_str).is_some_and(hex_with_alpha) {\n    return None;\n}\nColor::from_hex(p.get(\"stroke\")?.as_str()?)",
            "if hex_with_alpha(p.get(fill_key)?.as_str()?) { return None; }\nColor::from_hex(p.get(stroke_key)?.as_str()?)",
            "if hex_with_alpha(str_param(defaults, \"color\")?) { return None; }\nColor::from_hex(str_param(overrides, \"color\")?)",
            "if hex_with_alpha(params[\"color\"].as_str()?) { return None; }\nColor::from_hex(params[\"stroke\"].as_str()?)",
        ] {
            assert_eq!(in_function(body), 1, "{body}");
        }
    }

    #[test]
    fn a_checked_text_and_the_apps_own_text_are_not_reported() {
        for body in [
            "match p {\n    Value::String(s) if hex_with_alpha(s) => None,\n    Value::String(s) => Color::from_hex(s),\n    _ => None,\n}",
            "let s = p.as_str().filter(|s| !hex_with_alpha(s))?;\nColor::from_hex(s)",
            "p.as_str().filter(|s| !hex_with_alpha(s)).and_then(Color::from_hex)",
            "if let Some(s) = p.as_str() && !hex_with_alpha(s) && let Some(c) = Color::from_hex(s) {\n    return Some(c);\n}\nNone",
            // The name in the value of a `let` and in its `else` is the one around it.
            "let s = \"#fff\";\nif let Some(s) = named(p, Color::from_hex(s)) && let Some(s) = p.as_str() {\n    return name(s);\n} else {\n    return Color::from_hex(s);\n}",
            "if hex_with_alpha(p.as_str()?) {\n    return None;\n}\nlet s = p.as_str()?.trim();\nColor::from_hex(s)",
            "if p.get(\"color\").and_then(Value::as_str).is_some_and(hex_with_alpha) { return None; }\nColor::from_hex(p.get(\"color\")?.as_str()?)",
            "if p.get(key).and_then(Value::as_str).is_some_and(hex_with_alpha) { return None; }\nColor::from_hex(p.get(key)?.as_str()?)",
            "let s = p.as_str()?.to_owned();\nif hex_with_alpha(s.as_str()) { return None; }\nColor::from_hex(s.trim())",
            "let s = p.as_str();\nif s.filter(|_| ready()).is_some_and(hex_with_alpha) { return None; }\ns.and_then(Color::from_hex)",
            "if hex_with_alpha(str_param(overrides, \"color\")?) { return None; }\nColor::from_hex(str_param(overrides, \"color\")?)",
            "if params[\"color\"].as_str().is_some_and(hex_with_alpha) { return None; }\nColor::from_hex(params[\"color\"].as_str()?)",
            "let raw = p.as_str();\nif raw.is_some_and(hex_with_alpha) { return None; }\nif let Some(s) = raw { return Color::from_hex(s); }\nNone",
            "if p.as_str().is_some_and(hex_with_alpha) { return None; }\nmatch p.as_str() { Some(s) => Color::from_hex(s), None => None }",
            "match p.as_str() { Some(s) if !hex_with_alpha(s) => Color::from_hex(s), _ => None }",
            "let s = p.as_str()?.trim();\nColor::from_hex(s).filter(|_| !hex_with_alpha(s))",
            "let s = p.as_str();\nif s.is_some_and(hex_with_alpha) { return None; }\nColor::from_hex(s?)",
            "let s = p.as_str();\nif s.is_some_and(hex_with_alpha) { return None; }\nColor::from_hex(s.unwrap())",
            // The `as_str` of a `String` gives no `Option`.
            "let s = self.color.as_str();\nColor::from_hex(s)",
            "Color::from_hex(\"#ff0000\")",
            "Color::from_hex(&self.prefs.guide_color)",
            "Color::from_hex(self.color.as_str())",
            "Color::from_hex(found[\"hex\"].as_str()?)",
            "let hex = Color::BLACK.to_hex();\nColor::from_hex(&hex)",
            "match p {\n    Value::String(s) if Color::from_hex(s).is_none() => None,\n    _ => Some(Color::BLACK),\n}",
            "Fingerprint::from_hex(p.as_str()?)",
            // The text from outside only selects a color.
            "Color::from_hex(match p.get(\"mode\").and_then(Value::as_str) {\n    Some(\"dark\") => \"#000\",\n    _ => \"#fff\",\n})",
            "Color::from_hex(preset(p.as_str()?))",
            "match kind(p) { Kind::Preset(s) => Color::from_hex(s), _ => None }",
            // The pattern of another arm, and the one of another `match`.
            "let own = match p {\n    Value::String(s) => name(s),\n    _ => None,\n};\nmatch own {\n    Kind::Preset(s) => Color::from_hex(s),\n    _ => None,\n}",
            "match kind(p) {\n    Kind::Json(Value::String(s)) => name(s),\n    Kind::Preset(s) => Color::from_hex(s),\n}",
        ] {
            assert_eq!(in_function(body), 0, "{body}");
        }
    }

    #[test]
    fn a_text_is_followed_from_the_callers_of_its_function() {
        let resolve = "fn resolve(app: &App, color: &str) -> Option<Color> {\n    Color::from_hex(color)\n}\n";
        let call = "fn run(app: &App, p: &Value) -> Option<Color> {\n    resolve(app, p.get(\"color\")?.as_str()?)\n}\n";
        assert_eq!(hits_in(DIALOG, resolve).len(), 0);
        let both = format!("{resolve}{call}");
        let found = hits_in(DIALOG, &both);
        assert_eq!(found.iter().map(|hit| hit.line).collect::<Vec<_>>(), [2]);
        let check = "    if p.get(\"color\").and_then(Value::as_str).is_some_and(hex_with_alpha) {\n        return None;\n    }\n    resolve(";
        let checked = both.replace("    resolve(", check);
        assert_ne!(both, checked);
        assert_eq!(hits_in(DIALOG, &checked).len(), 0);
        // A call in a test does not ship.
        let tested =
            format!("{resolve}#[cfg(test)]\nmod tests {{\n    #[test]\n    {}}}\n", call.replace("fn run(app: &App, p: &Value)", "fn run()"));
        assert_eq!(hits_in(DIALOG, &tested).len(), 0);
    }

    #[test]
    fn only_the_readers_of_outside_values_are_read_and_an_allow_takes_a_reason() {
        let src = "fn color(p: &Value) -> Option<Color> {\n    Color::from_hex(p.as_str()?)\n}\n";
        assert_eq!(hits_in("crates/engine/src/cmd/layer.rs", src).len(), 1);
        assert!(hits_in("crates/svg/src/import/colors.rs", src).is_empty());
        assert!(hits_in("crates/ui-egui/src/dialogs/recolor/tests.rs", src).is_empty());
        let failed = finish(&hits_in(DIALOG, src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("hex-alpha") && failed.contains("hex_with_alpha"), "{failed}");
        let allowed = src.replace("    Color", "    // test-lint: allow hex-alpha the caller refused it\n    Color");
        assert_ne!(src, allowed);
        assert!(hits_in(DIALOG, &allowed).is_empty());
    }
}
