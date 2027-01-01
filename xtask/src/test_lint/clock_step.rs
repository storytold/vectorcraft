//! The `clock-step` rule: a step of a [`SystemTime`](std::time::SystemTime) finer than Windows
//! counts.
//!
//! A `SystemTime` holds nanoseconds on Linux and units of 100 ns on Windows, which drops the rest
//! of a duration added to it or taken from it. `clock + Duration::from_nanos(1)` is therefore the
//! same time as `clock` on Windows only. The rule reads `+`, `-`, `+=`, `-=`, `checked_add` and
//! `checked_sub` where the left side is a `SystemTime` and the right side is a duration whose
//! nanoseconds it can work out and that 100 does not divide. A side it cannot read is not reported.
//! An `Instant` and a plain `Duration` keep nanoseconds on every target, so steps of them pass.

use super::{
    File, Hit, Rule, WINDOWS_TARGET, blank, cfg_spans_of, cfg_value, contains, enclosing_open, in_regions, inner_binding, integer_literal, is_ident,
    item_at, let_binding, let_pattern_end, matching, norm, shadows_helper, skip_ws, split_args, statement_end, words,
};

/// The nanoseconds of one step of a Windows `SystemTime`.
const TICK: i128 = 100;

/// How many names and groups one operand is followed through.
const FUEL: usize = 16;

/// How many operands one step is worked out through: a constant can name another one many times
/// over.
const MAX_WORK: usize = 100_000;

thread_local! {
    static WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

type Span = (usize, usize);

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let m = &file.m;
    let clocks = [&b"SystemTime"[..], b"UNIX_EPOCH", b"modified", b"accessed", b"created"];
    if !clocks.iter().any(|clock| contains(m, clock)) || !(contains(m, b"from_nanos") || contains(m, b"Duration::new")) {
        return vec![];
    }
    let off_windows = |pred: &str| cfg_value(pred, &WINDOWS_TARGET) == Some(false);
    if module_cfgs.iter().any(|pred| off_windows(pred)) {
        return vec![];
    }
    // The code of a Windows build, where the steps and the names they read are looked up.
    let mut m = m.clone();
    for cfg in cfg_spans_of(&file.m, file.src, true).iter().filter(|cfg| off_windows(&cfg.pred)) {
        blank(&mut m, cfg.span.0, (cfg.span.1 + 1).min(file.m.len()));
    }
    let m = m.as_slice();
    (0..m.len())
        .filter(|&at| matches!(m[at], b'+' | b'-' | b'.'))
        .filter_map(|at| steps(m, at))
        .filter(|&(left, right)| {
            WORK.set(0);
            in_regions(&file.regions, right.0) && is_clock(m, left, FUEL) && sub_tick(m, right, FUEL)
        })
        .map(|(left, right)| {
            let step = norm(&m[right.0..right.1]);
            let mut hit = file.hit(right.0, Rule::ClockStep, file.test_at(right.0), format!("`{step}` is not a whole number of 100 ns steps"));
            // A change of either side counts, of what they are bound to, and of the test's attributes.
            hit.gates.extend(file.lines.of(left.0)..=file.lines.of(right.1));
            let attributes = file.tests.iter().find(|t| t.open <= right.0 && right.0 <= t.close).map(|t| (t.attr, t.fn_at));
            for (from, to) in definitions(m, (left.0, right.1), FUEL).into_iter().chain(attributes) {
                hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
            }
            hit
        })
        .collect()
}

/// The values of the names in `span`, of the names in those, and so on.
fn definitions(m: &[u8], span: Span, fuel: usize) -> Vec<Span> {
    let mut out = vec![];
    add_definitions(m, span, fuel, &mut out);
    out.into_iter().map(|(span, _)| span).collect()
}

/// Adds each definition once, with the most fuel it was reached with: one reached first at the end
/// of a long chain is followed again when a shorter one reaches it.
fn add_definitions(m: &[u8], (from, to): Span, fuel: usize, out: &mut Vec<(Span, usize)>) {
    let Some(fuel) = fuel.checked_sub(1) else { return };
    let mut at = from;
    while at < to {
        let len = m[at..to].iter().take_while(|&&c| is_ident(c) || c >= 0x80).count();
        if let Some(value) = std::str::from_utf8(&m[at..at + len]).ok().and_then(|name| value_of(m, name, at)) {
            let more = match out.iter_mut().find(|(span, _)| *span == value) {
                Some((_, left)) if *left >= fuel => false,
                Some((_, left)) => {
                    *left = fuel;
                    true
                }
                None => {
                    out.push((value, fuel));
                    true
                }
            };
            if more {
                add_definitions(m, value, fuel, out);
            }
        }
        at += len.max(1);
    }
}

/// The two sides of the addition or subtraction at `at`: an operator, or the `.` of a
/// `checked_add` or `checked_sub` call.
fn steps(m: &[u8], at: usize) -> Option<(Span, Span)> {
    if m[at] == b'.' {
        let name = skip_ws(m, at + 1);
        let end = name + [b"checked_add", b"checked_sub"].into_iter().find(|n| m[name..].starts_with(*n))?.len();
        let open = skip_ws(m, end);
        let close = matching(m, open).filter(|_| m.get(open) == Some(&b'('))?;
        // The method is called on the last operand of a sum.
        let mut from = sum_start(m, at);
        while from < at && term_end(m, from) < at {
            from = skip_ws(m, term_end(m, from) + 1);
        }
        let &[step] = split_args(m, open + 1, close).as_slice() else { return None };
        return Some(((from, at), step));
    }
    // `->`, and a sign with no operand before it.
    let before = m[..at].trim_ascii_end();
    if m.get(at + 1) == Some(&b'>') || !before.last().is_some_and(|&c| is_ident(c) || matches!(c, b')' | b']' | b'?')) {
        return None;
    }
    let from = skip_ws(m, at + 1 + usize::from(m.get(at + 1) == Some(&b'=')));
    Some(((sum_start(m, before.len()), before.len()), (from, term_end(m, from))))
}

/// The start of the sum that ends at `end`.
fn sum_start(m: &[u8], end: usize) -> usize {
    let (mut at, mut depth) = (end, 0usize);
    while at > 0 {
        match m[at - 1] {
            b')' | b']' => depth += 1,
            b'(' | b'[' if depth > 0 => depth -= 1,
            b'(' | b'[' | b'{' | b'}' | b',' | b';' | b'=' | b'|' | b'!' | b'<' | b'>' if depth == 0 => break,
            _ => {}
        }
        at -= 1;
    }
    let start = skip_ws(m, at);
    ["return", "in", "if", "while", "match"]
        .iter()
        .find(|k| m[start..end].starts_with(k.as_bytes()) && !m.get(start + k.len()).copied().is_some_and(is_ident))
        .map_or(start, |k| skip_ws(m, start + k.len()))
}

/// The end of the operand at `from`: the next `+`, `-` or delimiter outside its brackets.
fn term_end(m: &[u8], from: usize) -> usize {
    let mut at = from;
    while let Some(&c) = m.get(at) {
        match c {
            b'(' | b'[' => match matching(m, at) {
                Some(close) => at = close,
                None => break,
            },
            b'+' | b'-' | b',' | b';' | b')' | b']' | b'{' | b'}' | b'=' | b'<' | b'>' | b'!' | b'|' => break,
            b'&' if at > from => break,
            _ => {}
        }
        at += 1;
    }
    at
}

/// `span` without whitespace, references and parentheses around the whole of it.
fn bare(m: &[u8], (mut from, mut to): Span) -> Span {
    loop {
        from = skip_ws(m, from).min(to);
        to = from + m[from..to].trim_ascii_end().len();
        match m.get(from) {
            Some(b'&' | b'*') if from < to => from += 1,
            Some(b'(') if matching(m, from) == to.checked_sub(1) => (from, to) = (from + 1, to - 1),
            _ => return (from, to),
        }
    }
}

/// Whether 100 does not divide the nanoseconds of the duration at `span`.
fn sub_tick(m: &[u8], span: Span, fuel: usize) -> bool {
    remainder(m, span, fuel).is_some_and(|r| r != 0)
}

/// The nanoseconds of a duration, or the value of an integer, modulo [`TICK`]. Sums and products
/// keep the remainder, so a duration whose seconds are unknown still has one.
fn remainder(m: &[u8], span: Span, fuel: usize) -> Option<i128> {
    let fuel = fuel.checked_sub(1)?;
    let work = WORK.get();
    if work >= MAX_WORK {
        return None;
    }
    WORK.set(work + 1);
    let (from, to) = bare(m, span);
    let (mut at, mut sum, mut sign) = (from, 0, 1);
    loop {
        let start = skip_ws(m, at);
        let end = term_end(m, start).min(to);
        if start >= end {
            return None;
        }
        sum += sign * product(m, (start, end), fuel)?;
        if end == to {
            return Some(sum.rem_euclid(TICK));
        }
        sign = match m[end] {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        at = end + 1;
    }
}

fn product(m: &[u8], (from, to): Span, fuel: usize) -> Option<i128> {
    let (mut depth, mut start, mut value) = (0usize, from, 1);
    for at in from..=to {
        match m.get(at).filter(|_| at < to) {
            Some(b'(' | b'[') => depth += 1,
            Some(b')' | b']') => depth = depth.checked_sub(1)?,
            Some(b'/' | b'%') if depth == 0 => return None,
            // A `*` with nothing before it reads through a reference.
            Some(b'*') if depth == 0 && m[start..at].iter().all(u8::is_ascii_whitespace) => {}
            None | Some(b'*') if depth == 0 => {
                value = value * factor(m, (start, at), fuel)? % TICK;
                start = at + 1;
            }
            _ => {}
        }
    }
    Some(value)
}

fn factor(m: &[u8], span: Span, fuel: usize) -> Option<i128> {
    let (from, to) = bare(m, span);
    // `bare` takes the parentheses off a sum or a product.
    if (from, to) != span {
        return remainder(m, (from, to), fuel);
    }
    let text = norm(&m[from..to]);
    if let Some(value) = integer_literal(&text) {
        return Some(value % TICK);
    }
    if text == "Duration::ZERO" || text.ends_with("::Duration::ZERO") {
        return Some(0);
    }
    if let Some(value) = value_of(m, &text, from) {
        return remainder(m, value, fuel);
    }
    let open = from + m[from..to].iter().position(|&c| c == b'(')?;
    if matching(m, open) != to.checked_sub(1) {
        return None;
    }
    let path = norm(&m[from..open]);
    let (head, name) = path.rsplit_once("::")?;
    if head != "Duration" && !head.ends_with("::Duration") {
        return None;
    }
    let args = split_args(m, open + 1, to - 1);
    match (name, args.as_slice()) {
        ("from_nanos", &[nanos]) | ("new", &[_, nanos]) => remainder(m, nanos, fuel),
        ("from_micros" | "from_millis" | "from_secs" | "from_mins" | "from_hours" | "from_days" | "from_weeks", [_]) => Some(0),
        _ => None,
    }
}

/// The type and the value of the constant `name` that is in scope at `at`, from the innermost
/// block that declares it.
pub(super) fn constant(m: &[u8], name: &str, at: usize) -> Option<(Span, Span)> {
    words(m, name.as_bytes(), 0, m.len())
        .into_iter()
        .filter_map(|p| {
            let before = m[..p].trim_ascii_end();
            let declared = [&b"const"[..], b"static"].iter().any(|k| before.ends_with(k) && !words(m, k, before.len() - k.len(), p).is_empty());
            let colon = skip_ws(m, p + name.len());
            let eq = colon + m[colon..].iter().position(|&c| matches!(c, b'=' | b';'))?;
            if !declared || m[colon] != b':' || m[eq] != b'=' {
                return None;
            }
            let open = enclosing_open(m, p);
            let seen = open.is_none_or(|open| open < at && matching(m, open).is_some_and(|close| at < close));
            seen.then(|| (open, (colon + 1, eq), (eq + 1, statement_end(m, eq))))
        })
        .max_by_key(|&(open, ..)| open)
        .map(|(_, ty, value)| (ty, value))
}

/// The type (empty when none is written) and the value of the plain `let` that binds `name` at
/// `at`. A `mut` binding can hold another value by then, so it has no value here.
fn local(m: &[u8], name: &str, at: usize) -> Option<(Span, Option<Span>)> {
    let start = let_binding(m, name.as_bytes(), at)?;
    if inner_binding(m, name, at).is_some_and(|inner| inner > start) {
        return None;
    }
    let eq = let_pattern_end(m, start + 3);
    let pattern = skip_ws(m, start + 3);
    let colon = m[pattern..eq].iter().position(|&c| c == b':').map_or(eq, |p| pattern + p);
    let bound = norm(&m[pattern..colon]);
    let value = (eq + 1, statement_end(m, eq));
    let ty = ((colon + 1).min(eq), eq);
    if bound == name { Some((ty, Some(value))) } else { (bound.strip_prefix("mut") == Some(name)).then_some((ty, None)) }
}

/// The function whose body holds `at`: its `fn` and its body's braces.
fn function_at(m: &[u8], at: usize) -> Option<(usize, usize, usize)> {
    words(m, b"fn", 0, at).into_iter().rev().find_map(|f| item_at(m, f).filter(|&(_, _, open, close)| open < at && at < close).map(|i| (f, i.2, i.3)))
}

/// The parameter list of the function at `f`.
fn parameters(m: &[u8], f: usize, open: usize) -> Vec<Span> {
    let Some(list) = (f..open).find(|&p| m[p] == b'(') else { return vec![] };
    matching(m, list).map_or_else(Vec::new, |close| super::reach::param_spans(m, (list + 1, close)))
}

/// The value the name `text` is bound to at `at`.
fn value_of(m: &[u8], text: &str, at: usize) -> Option<Span> {
    if text.is_empty() || !text.bytes().all(|c| is_ident(c) || c >= 0x80) {
        return None;
    }
    let (f, open, close) = function_at(m, at).unwrap_or_default();
    if f < open && shadows_helper(m, f, open, close, text.as_bytes(), at) {
        // Bound by a parameter or a pattern unless a plain `let` gives the value.
        return local(m, text, at)?.1;
    }
    Some(constant(m, text, at)?.1)
}

fn names_clock(ty: &str) -> bool {
    let ty = ty.trim_start_matches('&');
    ty == "SystemTime" || ty.ends_with("::SystemTime")
}

/// Whether the first operand of the sum at `span` is a `SystemTime`.
fn is_clock(m: &[u8], span: Span, fuel: usize) -> bool {
    let Some(fuel) = fuel.checked_sub(1) else { return false };
    let (from, end) = bare(m, span);
    let (from, mut to) = bare(m, (from, term_end(m, from).min(end)));
    // What a value is unwrapped or copied with keeps its type.
    let mut unwrapped = false;
    loop {
        to = from + m[from..to].trim_ascii_end().len();
        let head = &m[from..to];
        if let Some(rest) = head.strip_suffix(b"?") {
            (to, unwrapped) = (from + rest.len(), true);
            continue;
        }
        let Some((dot, name)) = last_call(m, (from, to)) else { break };
        match name.as_str() {
            "unwrap" | "expect" => unwrapped = true,
            "clone" => {}
            "checked_add" | "checked_sub" if unwrapped => return is_clock(m, (from, dot), fuel),
            "modified" | "accessed" | "created" => return unwrapped,
            _ => return false,
        }
        to = dot;
    }
    let text = norm(&m[from..to]);
    if matches!(text.as_str(), "UNIX_EPOCH" | "SystemTime::UNIX_EPOCH" | "SystemTime::now()")
        || ["::UNIX_EPOCH", "::SystemTime::UNIX_EPOCH", "::SystemTime::now()"].iter().any(|s| text.ends_with(s) && text.starts_with("std::"))
    {
        return true;
    }
    if m.get(from) == Some(&b'(') {
        return is_clock(m, (from, to), fuel);
    }
    if let Some(name) = text.strip_suffix("()").or_else(|| text.split_once('(').map(|(name, _)| name).filter(|_| text.ends_with(')'))) {
        return returns_clock(m, name);
    }
    if text.is_empty() || !text.bytes().all(|c| is_ident(c) || c >= 0x80) {
        return false;
    }
    if let Some((ty, value)) = local(m, &text, from) {
        // A `mut` clock keeps its type, so its first value tells it.
        let value = value.or_else(|| Some((ty.1 + 1, statement_end(m, ty.1))));
        return if ty.0 < ty.1 { names_clock(&norm(&m[ty.0..ty.1])) } else { value.is_some_and(|v| is_clock(m, v, fuel)) };
    }
    if let Some((f, open, close)) = function_at(m, from) {
        let typed = parameters(m, f, open).into_iter().any(|(a, b)| {
            norm(&m[a..b])
                .split_once(':')
                .is_some_and(|(name, ty)| (name == text || name.strip_prefix("mut") == Some(text.as_str())) && names_clock(ty))
        });
        if typed {
            return inner_binding(m, &text, from).is_none();
        }
        if shadows_helper(m, f, open, close, text.as_bytes(), from) {
            return false;
        }
    }
    constant(m, &text, from).is_some_and(|((a, b), _)| names_clock(&norm(&m[a..b])))
}

/// The `.` and the name of the method call that ends `span`, when a value comes before it.
fn last_call(m: &[u8], (from, to): Span) -> Option<(usize, String)> {
    if m[from..to].last() != Some(&b')') {
        return None;
    }
    let open = (from..to).rev().find(|&p| m[p] == b'(' && matching(m, p) == Some(to - 1))?;
    let head = m[from..open].trim_ascii_end();
    let name = head.iter().rev().take_while(|&&c| is_ident(c)).count();
    let before = head[..head.len() - name].trim_ascii_end();
    let dot = from + before.strip_suffix(b".")?.len();
    Some((dot, String::from_utf8_lossy(&head[head.len() - name..]).into_owned()))
}

/// Whether every function of the file called `name` returns a `SystemTime`, and there is one.
fn returns_clock(m: &[u8], name: &str) -> bool {
    let mut found = words(m, b"fn", 0, m.len())
        .into_iter()
        .filter_map(|f| item_at(m, f).filter(|i| i.0 == name.as_bytes()).map(|i| norm(&m[f..i.2])))
        .map(|signature| signature.rsplit_once("->").is_some_and(|(_, ty)| names_clock(ty)))
        .peekable();
    found.peek().is_some() && found.all(|clock| clock)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    const DAY: &str = "const DAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);\n";
    const CLOCK: &str = "fn clock() -> SystemTime {\n    SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000)\n}\n";

    /// The notes of the `clock-step` hits of `src`.
    fn notes(src: &str) -> Vec<String> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "clock-step").map(|h| h.note).collect()
    }

    /// How many hits a test with `body` has, next to a clock function and a one-day constant.
    fn in_test(body: &str) -> usize {
        notes(&format!("{CLOCK}{DAY}#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    /// The test of the font menu's recheck time, with the step it took after that time.
    fn recheck(step: &str) -> String {
        format!(
            "{CLOCK}{DAY}#[test]\nfn the_recheck_follows_the_clock() {{\n    let mut app = app();\n{step}    assert_eq!(\n        \
             super::recently_added_recheck_at(&app, clock() + DAY + tick),\n        Some((clock() + DAY, true)),\n        \
             \"just after the recheck time\"\n    );\n}}\n"
        )
    }

    /// On Windows the recheck a nanosecond late came at the recheck time itself.
    #[test]
    fn a_step_of_one_nanosecond_is_found_and_one_of_a_hundred_passes() {
        let inline = recheck("").replace("DAY + tick", "DAY + std::time::Duration::from_nanos(1)");
        assert_eq!(notes(&inline), ["`std::time::Duration::from_nanos(1)` is not a whole number of 100 ns steps"]);
        assert_eq!(notes(&recheck("    let tick = std::time::Duration::from_nanos(1);\n")), ["`tick` is not a whole number of 100 ns steps"]);
        assert!(notes(&recheck("    let tick = std::time::Duration::from_nanos(100);\n")).is_empty());
    }

    #[test]
    fn every_way_to_write_the_step_is_read() {
        for step in [
            "let late = clock() + Duration::new(0, 1);",
            "let late = clock() + Duration::new(5, 250);",
            "const STEP: Duration = Duration::from_nanos(1);\nlet late = clock() - STEP;",
            "const NANOS: u64 = 1;\nlet late = clock() + Duration::from_nanos(NANOS);",
            "let step = DAY + Duration::from_nanos(1);\nlet late = clock() + step;",
            "let late = clock() + (DAY - Duration::from_nanos(1));",
            "let late = clock() + Duration::from_nanos(1) * 50;",
            "let late = clock() + (Duration::from_nanos(1) + Duration::from_nanos(2)) * 2;",
            "let late = clock() + Duration::from_nanos((2 + 3) * 5);",
            "let late = clock() + Duration::from_nanos(2 * (3 * 4));",
            "let late = clock().checked_add(Duration::from_nanos(1)).unwrap();",
            "let late = clock().checked_add(Duration::from_nanos(1),).unwrap();",
            "let mut now = clock();\nnow += Duration::from_nanos(1);",
        ] {
            assert_eq!(in_test(step), 1, "{step}");
        }
        for step in [
            "let late = clock() + Duration::new(0, 100);",
            "let late = clock() + Duration::from_micros(n);",
            "let late = clock() + Duration::from_nanos(50) * 2;",
            "let late = clock() + (Duration::from_nanos(20) + Duration::from_nanos(30)) * 2;",
            "let late = clock() + (DAY + Duration::from_nanos(60) + Duration::from_nanos(40));",
            "let late = clock() + Duration::from_nanos(n);",
            "let late = clock() + step();",
            "let late = clock() + Duration::from_nanos(1).checked_add(Duration::from_nanos(99)).unwrap();",
        ] {
            assert_eq!(in_test(step), 0, "{step}");
        }
    }

    /// A constant that names another one 64 times over, six levels deep, stops at the work limit.
    #[test]
    fn a_constant_that_names_another_many_times_has_a_limit() {
        let mut src = "const N0: u64 = 1;\n".to_owned();
        for level in 1..=6 {
            src += &format!("const N{level}: u64 = {};\n", vec![format!("N{}", level - 1); 64].join(" + "));
        }
        assert!(notes(&format!("{src}{CLOCK}#[test]\nfn t() {{\n    let late = clock() + Duration::from_nanos(N6);\n}}\n")).is_empty());
        assert_eq!(super::WORK.get(), super::MAX_WORK, "it stops at the limit");
        let hits = lint_file(
            "crates/x/src/tests.rs",
            &format!("{src}{CLOCK}#[test]\nfn t() {{\n    let late = clock() + Duration::from_nanos(N1);\n}}\n"),
            &Ctx::default(),
        );
        let step = hits.iter().find(|h| h.rule.id() == "clock-step").map(|h| h.gates.len());
        assert_eq!(step, Some(5), "the step, its definitions once each and the attribute");
    }

    #[test]
    fn every_way_to_write_the_clock_is_read() {
        let step = |clock: &str| in_test(&format!("{clock} + Duration::from_nanos(1);"));
        for clock in [
            "let late = SystemTime::now()",
            "let late = std::time::UNIX_EPOCH",
            "let late = std::fs::metadata(&path).unwrap().modified().unwrap()",
            "let now: SystemTime = make();\nlet late = now",
            "let now = clock() + DAY;\nlet late = now",
            "let late = clock().checked_add(DAY).unwrap()",
            "let late = (clock() + DAY)",
        ] {
            assert_eq!(step(clock), 1, "{clock}");
        }
        assert_eq!(notes("#[cfg(test)]\nmod tests {\n    fn later(now: SystemTime) -> SystemTime { now + Duration::from_nanos(1) }\n}\n").len(), 1);
        let metadata = "#[test]\nfn t() {\n    let late = std::fs::metadata(&path).unwrap().accessed().unwrap() + Duration::from_nanos(1);\n}\n";
        assert_eq!(notes(metadata).len(), 1, "no other clock in the file");
        assert_eq!(notes("const START: SystemTime = make();\n#[test]\nfn t() { assert!(f(START + Duration::from_nanos(1))); }\n").len(), 1);
    }

    /// An `Instant` and a `Duration` hold nanoseconds on Windows too.
    #[test]
    fn an_instant_and_a_plain_duration_may_take_any_step() {
        for clock in [
            "let late = Instant::now()",
            "let start = Instant::now();\nlet late = start",
            "let late = DAY",
            "let age = clock().elapsed().unwrap();\nlet late = age",
            "let late = clock().duration_since(UNIX_EPOCH).unwrap()",
            "let now = make();\nlet late = now",
            "let now = clock();\nlet now = Instant::now();\nlet late = now",
        ] {
            assert_eq!(in_test(&format!("{clock} + Duration::from_nanos(1);")), 0, "{clock}");
        }
    }

    /// Code no Windows test run builds, and code outside the tests, is left out.
    #[test]
    fn code_kept_off_windows_and_shipped_code_pass() {
        let step = "let late = clock() + Duration::from_nanos(1);";
        assert_eq!(in_test(&format!("#[cfg(windows)]\n{step}")), 1);
        assert_eq!(in_test(&format!("#[cfg(unix)]\n{step}")), 0);
        let steps = |windows: u32, other: u32| {
            in_test(&format!(
                "#[cfg(windows)]\nlet step = Duration::from_nanos({windows});\n#[cfg(not(windows))]\nlet step = Duration::from_nanos({other});\n\
                 let late = clock() + step;"
            ))
        };
        assert_eq!((steps(100, 1), steps(1, 100)), (0, 1), "the step of the Windows build");
        assert!(notes(&format!("{CLOCK}#[cfg(not(windows))]\n#[test]\nfn t() {{ {step} }}\n")).is_empty());
        let shipped = format!("{CLOCK}pub fn late() -> SystemTime {{ clock() + Duration::from_nanos(1) }}\n");
        assert!(lint_file("crates/x/src/lib.rs", &shipped, &Ctx::default()).is_empty());
    }

    /// A change of the step's own line is enough to report the sum that uses it.
    #[test]
    fn a_changed_definition_of_the_step_reports_the_sum() {
        let src = "const NANOS: u64 = 1;\n#[test]\nfn t() {\n    let step =\n        Duration::from_nanos(NANOS);\n    let x = 1;\n    assert!(f(SystemTime::now()\n        + step, x));\n}\n";
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "clock-step").unwrap();
        let reported: Vec<usize> = (1..=9).filter(|&line| touches(hit, Some(&[line].into()))).collect();
        assert_eq!((hit.line, reported), (8, vec![1, 2, 3, 4, 5, 7, 8]));
    }

    /// `C` is reached first at the end of the chain from `A`, with no fuel left for `D`, and then
    /// straight from the sum, which has enough.
    #[test]
    fn a_definition_reached_again_with_more_fuel_is_followed_again() {
        let src = "const A: u64 = B;\nconst B: u64 = C;\nconst C: u64 = D;\nconst D: u64 = 1;\nfn t() { x(A, C) }\n";
        let from = src.find("x(").unwrap();
        let spans = super::definitions(src.as_bytes(), (from, from + "x(A, C)".len()), 3);
        let values: Vec<&str> = spans.iter().map(|&(from, to)| src[from..to].trim()).collect();
        assert!(values.contains(&"1"), "{values:?}");
        assert_eq!(values.len(), 4, "each definition once: {values:?}");
    }

    #[test]
    fn a_reason_allows_the_step_and_a_bare_hit_fails_the_run() {
        let src = recheck("    let tick = std::time::Duration::from_nanos(1);\n");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("clock-step") && failed.contains("Duration::from_nanos(100)"), "{failed}");
        let allowed = src.replace("        super::rec", "        // test-lint: allow clock-step the value is never read back\n        super::rec");
        assert_ne!(src, allowed);
        assert!(notes(&allowed).is_empty());
    }
}
