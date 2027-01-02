//! The `translated-status` rule: a status message that is stored in the language of the interface.
//!
//! The status bar keeps its message in English, translates it with `i18n::msg` when it draws, and gives the same
//! text to agents and scripts. `app.status(tl!("No document"))` stores the translation instead, so an agent reads
//! another text in each language, and the message stays in the old language after the language is changed.
//!
//! In the code of the interface and the apps that ships, the rule reports a `tl!`, an `i18n::msg(…)` and the other
//! functions of [`TRANSLATORS`] in the argument of `.status(…)` and `.status_first(…)` of the app, or in the value of
//! `ui.status`. It follows a local that is the whole argument into its `let` or its `let Some(…)`, a parameter that is
//! the whole argument into the calls of its function in the same file, and a call of a function of the same file into
//! the texts that the function returns. The rule does not report:
//!
//! - a `tl_later!` or an `i18n::msg_n(…)`, which keep the English text;
//! - a `.status(…)` of another value than `app`, such as a badge that draws its text itself;
//! - a field with another path than `ui.status`, because the code that draws it can expect the translation;
//! - the text of a method, of a function in another file, or of a function that returns a `Result`.

use super::flow::{
    Callable, Source, Span, arguments, binding, callables, called, calls_of, code_of, holder, in_async_block, path_start, receiver, unborrowed,
    unnamed,
};
use super::loops::shipped;
use super::{
    File, Hit, Rule, block_tail_start, calls_at, contains, enclosing_open, is_assignment, is_ident, let_body, let_pattern_end, loop_body, matching,
    norm, plain_local, skip_ws, statement_end, top_level_at, words,
};

/// The methods of the app that store a status message.
const SETTERS: &[&str] = &["status", "status_first"];

/// The functions of `i18n` that translate, into the language of the interface or into the one that they are given.
const TRANSLATORS: &[&str] = &[
    "colon",
    "effect_menu_label",
    "effect_name",
    "label_or_name",
    "message",
    "message_keeping",
    "message_keeping_script_name",
    "msg",
    "msg_font_error",
    "msg_job",
    "msg_keeping",
    "msg_keeping_script_name",
    "msg_list",
    "msg_print_parts",
    "msg_with_reveal_error",
    "note",
    "numbered_label",
    "page_box_name",
    "status_tool_name",
    "t",
    "t_id",
    "t_name",
    "tn",
    "toast_text",
    "tool_name",
    "tr",
    "tr_ctx",
    "tr_ctx_row",
    "tr_id",
    "trn",
];

/// What is followed on the way to a text, for the function or the closure at the index: the texts that it returns, or
/// what its callers give the parameter at the second index. A step is taken once on a way, so each way ends.
type Step = (usize, Option<usize>);

/// The code of a file that ships, and its functions.
struct Code<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    all: Vec<Callable>,
}

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let interface = file.path.starts_with("crates/ui-") || file.path.starts_with("apps/");
    let translates = contains(&file.m, b"tl!") || contains(&file.m, b"i18n::");
    if !interface || !translates || !contains(&file.m, b"status") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let set = calls_at(&m, 0, m.len()).into_iter().filter(|(at, name, method)| *method && SETTERS.contains(&name.as_str()) && is_app(&m, *at));
    let given = set.filter_map(|(at, ..)| match arguments(&m, at)[..] {
        [message] => Some((at, message)),
        _ => None,
    });
    let messages: Vec<(usize, Span)> =
        given.chain(words(&m, b"status", 0, m.len()).into_iter().filter_map(|at| Some((at, stored(&m, at)?)))).collect();
    if messages.is_empty() {
        return vec![];
    }
    let code = Code { file, all: callables(&m), m: &m };
    messages.into_iter().flat_map(|(at, message)| code.hits(at, message)).collect()
}

impl Code<'_> {
    /// A hit for each translated text that the message stored at `at` can be.
    fn hits(&self, at: usize, message: Span) -> Vec<Hit> {
        let set = self.file.lines.of(at);
        let hit = |places: Vec<usize>| {
            let lines: Vec<usize> = places.iter().map(|&place| self.file.lines.of(place)).collect();
            let note = if lines[0] == set { String::new() } else { format!(", set on line {set},") };
            let note = format!("the status bar's message{note} is stored in the language of the interface");
            let hit = self.file.hit(places[0], Rule::TranslatedStatus, "", note);
            // A change of any of the places counts.
            Hit { gates: lines.into_iter().chain([set]).collect(), ..hit }
        };
        self.translated(message, at, &[]).into_iter().map(hit).collect()
    }

    /// The translated texts that `span`, used at `at`, can be, each as its places: where it is translated, and then
    /// where it is passed on, which includes each use of a local or a parameter on the way and the parameter lists.
    /// `span` is read as the value of the local that it names, as that argument of each call of the function whose
    /// parameter it names, or as an expression. `way` is what has been followed up to here.
    fn translated(&self, span: Span, at: usize, way: &[Step]) -> Vec<Vec<usize>> {
        let (from, to) = unborrowed(self.m, span);
        let text = norm(&self.m[from..to]);
        let copies = [".clone()", ".into()", ".to_owned()", ".to_string()", ".as_ref()", ".as_deref()"];
        let name = copies.iter().find_map(|end| text.strip_suffix(end)).unwrap_or(&text);
        let bound = plain_local(name).then(|| binding(self.m, &self.all, name, at)).flatten();
        let value = match bound {
            Some((place, Some(Source::Let(value)))) => Some((place, value)),
            Some((place, None)) => some_value(self.m, place, name).map(|value| (place, value)),
            _ => None,
        };
        if let Some((place, value)) = value.filter(|(_, value)| value.0 < at) {
            return passed_on(self.translated(value, value.0, way), &[place, value.0, from]);
        }
        match bound {
            Some((_, Some(Source::Param(callee, index)))) if !way.contains(&(callee, Some(index))) => {
                let way = [way, [(callee, Some(index))].as_slice()].concat();
                let calls = calls_of(self.file, &self.all, callee).into_iter();
                let given = calls.filter_map(|(call, arguments)| {
                    let text = self.translated(*arguments.get(index)?, call, &way);
                    // The order of the arguments decides which one the parameter gets.
                    let starts = arguments.iter().map(|argument| skip_ws(self.m, argument.0));
                    Some(passed_on(text, &[call].into_iter().chain(starts).collect::<Vec<_>>()))
                });
                let texts = given.flatten().collect();
                passed_on(texts, &[self.parameter_lines(callee), vec![from]].concat())
            }
            _ => Some(self.in_expression((from, to), way)).filter(|places| !places.is_empty()).into_iter().collect(),
        }
    }

    /// A place in each line of the parameter list of `callee`: a change of any of them can give a parameter another
    /// argument of the calls.
    fn parameter_lines(&self, callee: usize) -> Vec<usize> {
        let (open, close) = self.all[callee].list;
        let starts = (open..close).filter(|&at| at == open || self.m[at - 1] == b'\n');
        starts.map(|at| skip_ws(self.m, at)).filter(|&at| at < close).collect()
    }

    /// Where the expression `span` is translated, by itself or in the functions of the file that it calls.
    fn in_expression(&self, span: Span, way: &[Step]) -> Vec<usize> {
        let of_call = |(at, name, method): (usize, String, bool)| {
            let translates = translates(self.m, at, &name);
            if !translates && (method || name.ends_with('!')) || !in_value(self.m, span, at) {
                return vec![];
            }
            if translates {
                return vec![at];
            }
            let mut places: Vec<usize> = called(self.file, &self.all, &name, at).into_iter().flat_map(|callee| self.returned(callee, way)).collect();
            if !places.is_empty() {
                places.push(at);
            }
            places
        };
        calls_at(self.m, span.0, span.1).into_iter().flat_map(of_call).collect()
    }

    /// Where the texts that the function or the closure `callee` returns are translated.
    fn returned(&self, callee: usize, way: &[Step]) -> Vec<usize> {
        if way.contains(&(callee, None)) || !self.gives_text(callee) {
            return vec![];
        }
        let own = &self.all[callee];
        // What the callers give a parameter of `callee` is not the text of this call.
        let steps: Vec<Step> = (0..own.params.len()).map(Some).chain([None]).map(|step| (callee, step)).collect();
        let way = [way, steps.as_slice()].concat();
        let (from, to) = code_of(self.m, own);
        let leaves =
            |&at: &usize| holder(&self.all, at) == Some(callee) && unnamed(self.m, &self.all, at).is_none() && !in_async_block(self.m, from, at);
        let early = words(self.m, b"return", from, to).into_iter().filter(leaves).map(|at| (return_value(self.m, at, to), Some(at)));
        let tail = ((block_tail_start(self.m, from, to), to), None);
        let texts = early.chain([tail]).map(|(value, at)| passed_on(self.translated(value, value.0, &way), at.as_slice()));
        texts.flat_map(|texts| texts.concat()).collect()
    }

    /// Whether the function or the closure returns a text. A closure that does not name its return type can return one.
    fn gives_text(&self, callee: usize) -> bool {
        let own = &self.all[callee];
        let closure = own.scope.is_some();
        // The return type of a closure is between its parameters and its code.
        let (from, to) = if closure { (own.body.0 + 1, code_of(self.m, own).0) } else { (own.span.0, own.body.0) };
        let to = words(self.m, b"where", from, to).first().copied().unwrap_or(to);
        let signature = norm(&self.m[from..to]);
        top_level_at(&signature, "->").last().map_or(closure, |&arrow| {
            let given = &signature[arrow..];
            ["str", "String"].iter().any(|text| given.contains(text)) && !given.contains("Result")
        })
    }
}

/// `texts` with the places `by`, which pass each of them on.
fn passed_on(mut texts: Vec<Vec<usize>>, by: &[usize]) -> Vec<Vec<usize>> {
    for places in &mut texts {
        places.extend(by);
    }
    texts
}

/// The value that the `let Some(name)` at `at` reads, up to the `&&`, the block or the `else` after it. A value that holds
/// a block itself, as a `match` does, is not read.
fn some_value(m: &[u8], at: usize, name: &str) -> Option<Span> {
    let pattern = at + "let".len();
    let equals = m[at..].starts_with(b"let").then(|| let_pattern_end(m, pattern))?;
    if norm(&m[pattern..equals]) != format!("Some({name})") || !is_assignment(m, equals) {
        return None;
    }
    let mut end = equals + 1;
    while end < m.len() && !matches!(m[end], b'{' | b';') && !m[end..].starts_with(b"&&") {
        end = if matches!(m[end], b'(' | b'[') { matching(m, end)? + 1 } else { end + 1 };
    }
    let value = m[..end].trim_ascii_end();
    let before_else = value.strip_suffix(b"else").filter(|value| !value.last().is_some_and(|&c| is_ident(c)));
    Some((equals + 1, before_else.unwrap_or(value).len()))
}

/// Whether the call of `name` at `at` gives a text in the language of the interface.
fn translates(m: &[u8], at: usize, name: &str) -> bool {
    let of_i18n = || m[path_start(m, at)..at].strip_suffix(b"i18n::").is_some_and(|path| path.is_empty() || path.ends_with(b"::"));
    name == "tl!" || TRANSLATORS.contains(&name) && of_i18n()
}

/// The value of the `return` at `at` in the code up to `to`: it ends at the `;`, at the `,` of a `match` arm or with the
/// block.
fn return_value(m: &[u8], at: usize, to: usize) -> Span {
    let from = at + "return".len();
    let mut end = from;
    while end < to && !b";,)]}".contains(&m[end]) {
        end = match m[end] {
            b'(' | b'[' | b'{' => matching(m, end).map_or(to, |close| close + 1),
            _ => end + 1,
        };
    }
    (from, end.min(to))
}

/// Whether `at` contributes to the message rather than choosing a branch or running before a block's tail.
fn in_value(m: &[u8], (from, to): Span, at: usize) -> bool {
    ![b"if".as_slice(), b"match"].into_iter().any(|keyword| {
        words(m, keyword, from, at).into_iter().filter(|&start| !m[..start].ends_with(b"r#")).any(|start| {
            let end = enclosing_open(m, start).and_then(|open| matching(m, open)).map_or(to, |close| to.min(close));
            let m = &m[..end];
            let head = skip_ws(m, start + keyword.len());
            let guard = if keyword == b"if" { guard_end(m, head) } else { None };
            let branch = guard.or_else(|| {
                if keyword == b"if" && m[head..].starts_with(b"let") && !m.get(head + 3).copied().is_some_and(is_ident) {
                    let_body(m, head + 3).map(|(_, open, _)| open)
                } else {
                    loop_body(m, head).map(|(open, _)| open)
                }
            });
            branch.is_some_and(|open| at < open)
        })
    }) && std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open))
        .take_while(|&open| open >= from)
        .filter(|&open| m[open] == b'{')
        .all(|open| matching(&m[..to], open).is_none_or(|close| at >= block_tail_start(m, open + 1, close)))
}

/// The `=>` after the condition at `from`, when it is the guard of a `match` arm.
fn guard_end(m: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    while at < m.len() {
        match m[at] {
            b'(' | b'[' => at = matching(m, at)? + 1,
            b'{' | b',' | b';' => return None,
            b'=' if m[at..].starts_with(b"=>") => return Some(at),
            _ => at += 1,
        }
    }
    None
}

/// Whether the method at `at` is called on the app: `app.status`, `self.app.status`.
fn is_app(m: &[u8], at: usize) -> bool {
    let (from, to) = receiver(m, at);
    m[from..to].trim_ascii().strip_suffix(b"app").is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c)))
}

/// The value that an assignment gives the `status` at `at` of the app's `ui`.
fn stored(m: &[u8], at: usize) -> Option<Span> {
    let equals = skip_ws(m, at + "status".len());
    let (from, to) = receiver(m, at);
    let of_ui = m[from..to].trim_ascii().strip_suffix(b"ui").is_some_and(|before| before.trim_ascii_end().ends_with(b"."));
    (of_ui && is_assignment(m, equals)).then(|| (equals + 1, statement_end(m, equals)))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "translated-status").collect()
    }

    /// The lines with a hit in a function with `body`, whose first line is line 2.
    fn found(body: &str) -> Vec<usize> {
        let src = format!("fn close(app: &mut App, name: &str) {{\n{body}\n}}\n");
        hits_in("crates/ui-egui/src/closed.rs", &src).into_iter().map(|h| h.line).collect()
    }

    #[test]
    fn a_stored_translation_is_reported() {
        for (body, line) in [
            ("app.status(tl!(\"No document\"));", 2),
            ("app.status(tl!(\"No document\").to_string());", 2),
            ("self.app.status(tl!(\"No document\"));", 2),
            ("app\n    .status(\n        crate::i18n::fmt(tl!(\"{name} is open\"), &[(\"name\", name)]),\n    );", 4),
            ("app.status(format!(\"{} {name}\", tl!(\"Could not open\")));", 2),
            ("app.status(if first { tl!(\"No variable\") } else { tl!(\"No data set\") });", 2),
            ("match r {\n    Err(e) => app.status(tl!(\"No document\")),\n    Ok(_) => {}\n}", 3),
            ("app.status(match r {\n    Some(n) if n == 0 => tl!(\"No data set\"),\n    _ => \"Ready\",\n});", 3),
            ("app.status(match r {\n    Some(n) => if n { \"Ready\" } else { \"Waiting\" },\n    None => tl!(\"No data set\"),\n});", 4),
            ("app.status_first(tl!(\"Safe Mode is on\"));", 2),
            ("app.ui.status = tl!(\"No document\").into();", 2),
            ("let reason = tl!(\"No document\");\nlog(reason);\napp.status(reason);", 2),
            ("let reason = crate::i18n::fmt(tl!(\"{name} is open\"), &[]);\napp.status(reason.clone());", 2),
            ("let reason = tl!(\"No document\");\nlet shown = reason;\napp.status(shown);", 2),
            ("app.status(crate::i18n::msg(&error));", 2),
            ("app.status(crate::i18n::tr_id(lang, id, name));", 2),
            ("app.status(crate::i18n::effect_name(lang, id).unwrap_or_default());", 2),
            ("app.status(crate::i18n::message(crate::i18n::current(), &error));", 2),
            ("app.ui.status = i18n::tn(n, \"1 file\", \"{n} files\");", 2),
            ("if let Some(reason) = first.then(|| tl!(\"No document\")) {\n    app.status(reason);\n}", 2),
            (
                "let refusal = match r {\n    Ok(_) => None,\n    Err(_) => Some(tl!(\"No document\")),\n};\nif first && let Some(reason) = refusal.as_deref() {\n    app.status(reason);\n}",
                4,
            ),
            ("let Some(reason) = first.then(|| tl!(\"No document\")) else { return };\napp.status(reason);", 2),
            ("let refusal = first.then(|| tl!(\"No document\"));\nlet Some(reason) = refusal else { return };\napp.status(reason);", 2),
            (
                "let label = |name: &str| {\n    log(name);\n    crate::i18n::fmt(tl!(\"{name} is open\"), &[(\"name\", name)])\n};\napp.status(label(\"a\"));",
                4,
            ),
        ] {
            assert_eq!(found(body), [line], "{body}");
        }
    }

    /// The lines with a hit in a file of the interface.
    fn lines_in(src: &str) -> Vec<usize> {
        hits_in("crates/ui-egui/src/closed.rs", src).into_iter().map(|h| h.line).collect()
    }

    #[test]
    fn a_translation_that_a_function_of_the_file_returns_is_reported() {
        let stored = "fn close(app: &mut App) {\n    app.status(format!(\"{}…\", label(app)));\n}\n";
        for (function, line) in [
            ("fn label(app: &App) -> &'static str {\n    tl!(\"Tracing the image\")\n}\n", 5),
            (
                "fn label(app: &App) -> String {\n    let n = app.rows();\n    if n == 0 {\n        return tl!(\"No rows\").into();\n    }\n    format!(\"{n}\")\n}\n",
                7,
            ),
            ("fn label(app: &App) -> Cow<'static, str> {\n    let text = crate::i18n::msg(app.reason());\n    text.into()\n}\n", 5),
            (
                "fn label(app: &App) -> String {\n    match app.kind() {\n        None => return tl!(\"No document\").into(),\n        Some(kind) => kind.name(),\n    }\n}\n",
                6,
            ),
            (
                "fn label(app: &App) -> Option<String> {\n    name(app)\n}\nfn name(app: &App) -> Option<String> {\n    Some(tl!(\"Layer\").into())\n}\n",
                8,
            ),
            ("fn label<F>(app: F) -> String\nwhere\n    F: Fn() -> bool,\n{\n    tl!(\"Layer\").into()\n}\n", 8),
        ] {
            assert_eq!(lines_in(&format!("{stored}{function}")), [line], "{function}");
        }
        let optional = "fn close(app: &mut App) {\n    if let Some(reason) = refusal(app) {\n        app.status(reason);\n    }\n}\nfn refusal(app: &App) -> Option<&'static str> {\n    (!app.open()).then_some(tl!(\"No document\"))\n}\n";
        assert_eq!(lines_in(optional), [7]);
        for function in [
            "fn label(app: &App) -> &'static str {\n    tl_later!(\"Tracing the image\")\n}\n",
            "fn label(app: &App) -> String {\n    log(tl!(\"Opening\"));\n    app.name()\n}\n",
            "fn label(app: &App) -> String {\n    label(app)\n}\n",
            "fn label(app: &App) -> Result<String, String> {\n    if app.busy() {\n        return Err(tl!(\"Busy\").into());\n    }\n    Ok(app.name())\n}\n",
            "fn label(app: &App) -> usize {\n    tl!(\"Layer\").len()\n}\n",
            "fn label(app: &App) -> String {\n    let shown = || { return tl!(\"Layer\"); };\n    app.name(shown)\n}\n",
            "fn label(app: &App) -> String {\n    app.each(|row| {\n        if row.first() {\n            return tl!(\"Layer\");\n        }\n        row.name()\n    });\n    app.name()\n}\n",
            "fn label(app: &App) -> &'static str {\n    let future = async { return tl!(\"Busy\"); };\n    let other = async move { if app.busy() { return tl!(\"Busy\"); } \"Ready\" };\n    \"Ready\"\n}\n",
            // The text of another call.
            "fn label(name: &str) -> String {\n    name.to_string()\n}\nfn show(ui: &mut Ui) {\n    ui.label(label(tl!(\"Layer\")));\n}\n",
            // The function is in another file.
            "use super::label;\nfn show(ui: &mut Ui) {\n    ui.label(tl!(\"Layer\"));\n}\n",
        ] {
            assert_eq!(lines_in(&format!("{stored}{function}")), [0; 0], "{function}");
        }
    }

    #[test]
    fn a_translation_given_to_a_function_that_stores_it_is_reported() {
        let stores = "fn announce(app: &mut App, text: &str) {\n    app.announce(text);\n    app.status(text);\n}\n";
        for (calls, lines) in [
            (
                "fn close(app: &mut App) {\n    announce(app, tl!(\"No document\"));\n    announce(app, \"Ready\");\n    announce(app, tl!(\"No variable\"));\n}\n",
                vec![6, 8],
            ),
            ("fn close(app: &mut App) {\n    let text = tl!(\"No document\");\n    announce(app, &text);\n}\n", vec![6]),
            (
                "fn close(app: &mut App) {\n    tell(app, tl!(\"No document\"));\n}\nfn tell(app: &mut App, reason: &str) {\n    announce(app, reason);\n}\n",
                vec![6],
            ),
            (
                "fn tell(app: &mut App, first: &str, then: &str) {\n    announce(app, first);\n    announce(app, then);\n}\nfn close(app: &mut App) {\n    tell(app, \"Ready\", tl!(\"No document\"));\n}\n",
                vec![10],
            ),
            ("fn close(app: &mut App) {\n    announce(app, tl_later!(\"No document\"));\n    log(app, tl!(\"No document\"));\n}\n", vec![]),
            // The translation is in the tests of the file.
            (
                "fn close(app: &mut App) {\n    announce(app, \"Ready\");\n}\n#[cfg(test)]\nmod tests {\n    fn tell(app: &mut App) {\n        super::announce(app, tl!(\"No document\"));\n    }\n}\n",
                vec![],
            ),
        ] {
            assert_eq!(lines_in(&format!("{stores}{calls}")), lines, "{calls}");
        }
    }

    #[test]
    fn an_english_status_and_other_texts_are_not_reported() {
        for body in [
            "app.status(\"No document\");",
            "app.status(crate::i18n::fmt(\"{name} is open\", &[(\"name\", name)]));",
            "app.status(tl_later!(\"No document\"));",
            "app.status(crate::i18n::msg_n(n, \"1 file\", \"{n} files\", &[]));",
            "ui.label(crate::i18n::msg(&error)); app.status(error);",
            "app.status(queue.t(\"Ready\")); app.status(far::msg(&error)); ui.label(i18n::t(\"Ready\"));",
            "app.status(error);",
            "let read = || -> Result<String, String> { Err(tl!(\"Busy\").into()) };\napp.status(read().unwrap_or_else(|_| \"Ready\".into()));",
            "app.status(match label { s if s == tl!(\"Open\") => \"Ready\", _ => \"Waiting\" });",
            "ui.label(tl!(\"No document\")); app.status(\"No document\");",
            "let label = tl!(\"No document\"); let label = message(r); app.status(label); ui.label(label);",
            "if let Some(reason) = refusal(app) && shown == tl!(\"Open\") { app.status(reason); }",
            "let Some(reason) = refusal(app) else { return ui.label(tl!(\"Ready\")) }; app.status(reason);",
            "if let Some(row) = first.then(|| tl!(\"Open\")) { app.status(reason); }",
            // Another `status`.
            "Badge::new().status(tl!(\"Ready\")).show(ui);",
            "row.status(tl!(\"Ready\"));",
            "let status = tl!(\"Ready\"); ui.label(status);",
            "let row = Row { status: tl!(\"Ready\") };",
            "self.status = Some(tl!(\"Ready\"));",
            "if app.ui.status == tl!(\"Ready\") { close(); }",
            "app.status_shown(tl!(\"Ready\"));",
            "// test-lint: allow translated-status the text names a menu item\napp.status(tl!(\"Ready\"));",
        ] {
            assert_eq!(found(body), [0; 0], "{body}");
        }
        let src = "fn close(app: &mut App) {\n    app.status(tl!(\"No document\"));\n}\n";
        for (path, count) in [
            ("crates/ui-dialogs/src/variables.rs", 1),
            ("apps/vectorcraft/src/main.rs", 1),
            ("crates/engine/src/session.rs", 0),
            ("crates/ui-egui/src/closed/tests.rs", 0),
        ] {
            assert_eq!(hits_in(path, src).len(), count, "{path}");
        }
        assert_eq!(hits_in("crates/ui-egui/src/closed.rs", &format!("#[cfg(test)]\nmod checks {{\n{src}}}\n")).len(), 0);
    }

    #[test]
    fn a_change_of_any_place_between_the_translation_and_the_status_counts() {
        let src = "fn close(app: &mut App) {\n    let reason = tl!(\"No document\");\n    log(reason);\n    app.status(reason);\n}\n";
        let branches = "fn close(app: &mut App) {\n    app.status(if first {\n        tl!(\"No variable\")\n    } else {\n        tl!(\"No data set\")\n    });\n}\n";
        let block = concat!(
            "fn close(app: &mut App) {\n",
            "    app.status({\n",
            "        log(tl!(\"Opening\"));\n",
            "        if first {\n",
            "            log(tl!(\"Checking\"));\n",
            "            tl!(\"No variable\")\n",
            "        } else {\n",
            "            match r {\n",
            "                Ok(_) => tl!(\"No data set\"),\n",
            "                Err(_) => { tl!(\"Could not open\") }\n",
            "            }\n",
            "        }\n",
            "    });\n",
            "}\n",
        );
        let choices = concat!(
            "fn close(app: &mut App) {\n",
            "    app.status(if name ==\n",
            "        tl!(\"Ready\") {\n",
            "        crate::i18n::fmt(tl!(\"{name} is open\"), &[])\n",
            "    } else {\n",
            "        match label(tl!(\"Open\")) {\n",
            "            true => format!(\"{}\", tl!(\"No document\")),\n",
            "            false => \"Ready\",\n",
            "        }\n",
            "    });\n",
            "}\n",
        );
        let functions = concat!(
            "fn close(app: &mut App) {\n",
            "    let text = label();\n",
            "    log(app);\n",
            "    tell(app, &text);\n",
            "}\n",
            "fn tell(app: &mut App, text: &str) {\n",
            "    app.status(text);\n",
            "}\n",
            "fn label() -> String {\n",
            "    named(\"a\")\n",
            "}\n",
            "fn named(name: &str) -> String {\n",
            "    crate::i18n::fmt(tl!(\"{name} is open\"), &[(\"name\", name)])\n",
            "}\n",
        );
        for (src, lines) in [
            (src, vec![2, 4]),
            (branches, vec![2, 3, 5]),
            (block, vec![2, 6, 9, 10]),
            (choices, vec![2, 4, 7]),
            (functions, vec![2, 4, 6, 7, 10, 13]),
        ] {
            assert_eq!(counting(src), lines, "{src}");
        }
    }

    /// The lines of `src`, a file of the interface with one hit, whose change counts for the hit.
    fn counting(src: &str) -> Vec<usize> {
        let hits = hits_in("crates/ui-egui/src/closed.rs", src);
        assert_eq!(hits.len(), 1, "{src}");
        (1..=src.lines().count()).filter(|&line| touches(&hits[0], Some(&[line].into()))).collect()
    }

    #[test]
    fn a_change_of_the_line_that_uses_a_translated_local_counts() {
        let early = concat!(
            "fn close(app: &mut App) {\n",
            "    app.status(label(app));\n",
            "}\n",
            "fn label(app: &App) -> String {\n",
            "    let english = \"Ready\";\n",
            "    let translated = tl!(\"No document\");\n",
            "    if app.busy() {\n",
            "        return translated.into();\n",
            "    }\n",
            "    english.into()\n",
            "}\n",
        );
        let tail = concat!(
            "fn close(app: &mut App) {\n",
            "    app.status(label(app));\n",
            "}\n",
            "fn label(app: &App) -> &'static str {\n",
            "    let english = \"Ready\";\n",
            "    let translated = tl!(\"No document\");\n",
            "    log(english);\n",
            "    translated\n",
            "}\n",
        );
        let optional = concat!(
            "fn close(app: &mut App) {\n",
            "    let refusal = first.then(|| tl!(\"No document\"));\n",
            "    log(app);\n",
            "    if let Some(reason) = refusal {\n",
            "        app.status(\n",
            "            reason,\n",
            "        );\n",
            "    }\n",
            "}\n",
        );
        // The `return` is on another line than the translation.
        let wrapped = concat!(
            "fn close(app: &mut App) {\n",
            "    app.status(label(app));\n",
            "}\n",
            "fn label(app: &App) -> String {\n",
            "    if app.busy() {\n",
            "        return crate::i18n::fmt(\n",
            "            tl!(\"{name} is open\"),\n",
            "            &[(\"name\", app.name())],\n",
            "        );\n",
            "    }\n",
            "    \"Ready\".into()\n",
            "}\n",
        );
        // The `let` is on another line than its value.
        let bound = concat!(
            "fn close(app: &mut App) {\n",
            "    let reason =\n",
            "        tl!(\"No document\");\n",
            "    log(app);\n",
            "    app.status(reason);\n",
            "}\n",
        );
        for (src, lines) in
            [(early, [2, 6, 8].as_slice()), (tail, &[2, 6, 8]), (optional, &[2, 4, 5, 6]), (wrapped, &[2, 6, 7]), (bound, &[2, 3, 5])]
        {
            assert_eq!(counting(src), lines, "{src}");
        }
        for (src, english) in
            [(early, early.replace("return translated", "return english")), (tail, tail.replace("    translated\n", "    english\n"))]
        {
            assert_ne!(src, english);
            assert_eq!(lines_in(&english), [0; 0], "{english}");
        }
    }

    #[test]
    fn a_change_of_the_parameters_that_a_translation_goes_through_counts() {
        let function = concat!(
            "fn tell(\n",
            "    app: &mut App,\n",
            "    then: &str,\n",
            "    first: &str,\n",
            ") {\n",
            "    app.status(first);\n",
            "}\n",
            "fn close(app: &mut App) {\n",
            "    tell(app, \"Ready\", tl!(\"No document\"));\n",
            "}\n",
        );
        let closure = concat!(
            "fn close(app: &mut App) {\n",
            "    let tell = |\n",
            "        then: &str,\n",
            "        first: &str,\n",
            "    | {\n",
            "        app.status(first);\n",
            "    };\n",
            "    tell(\"Ready\", tl!(\"No document\"));\n",
            "}\n",
        );
        let used = concat!(
            "fn tell(app: &mut App, text: &str) {\n",
            "    app.status(\n",
            "        text,\n",
            "    );\n",
            "}\n",
            "fn close(app: &mut App) {\n",
            "    tell(app, tl!(\"No document\"));\n",
            "}\n",
        );
        let arguments = concat!(
            "fn tell(app: &mut App, first: &str, then: &str) {\n",
            "    app.status(first);\n",
            "}\n",
            "fn close(app: &mut App) {\n",
            "    tell(\n",
            "        app,\n",
            "        tl!(\"No document\"),\n",
            "        \"Ready\",\n",
            "    );\n",
            "}\n",
        );
        for (src, lines) in
            [(function, [1, 2, 3, 4, 6, 9].as_slice()), (closure, &[2, 3, 4, 6, 8]), (used, &[1, 2, 3, 7]), (arguments, &[1, 2, 5, 6, 7, 8])]
        {
            assert_eq!(counting(src), lines, "{src}");
        }
        let swapped = function.replace("    then: &str,\n    first: &str,\n", "    first: &str,\n    then: &str,\n");
        assert_ne!(function, swapped);
        assert_eq!(lines_in(&swapped), [0; 0]);
    }
}
