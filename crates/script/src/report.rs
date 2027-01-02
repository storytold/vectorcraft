//! `$`, `vc.log`, and where in the script's files a run's errors are.

use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_js::{Data, HostError, HostFunction, HostItem, LimitKind, LoadError, LoadedModule, Realm, RunError, RunErrorKind};

use super::{Host, Link, MAX_LOG_BYTES, MAX_LOG_LINES, bump, console, current, data_size, dollar, include, to_json};

/// `vc.log(value)`: adds `value` to the run's log, which its report gives.
pub fn vc_log(host: &Host, args: Vec<Data>) -> std::result::Result<Data, HostError> {
    let entry = args.first().unwrap_or(&Data::Undefined);
    let bytes = data_size(entry) as usize;
    if host.log.borrow().len() >= MAX_LOG_LINES || host.log_bytes.get().saturating_add(bytes) > MAX_LOG_BYTES {
        return Err(HostError::Range(LOG_FULL.to_string()));
    }
    host.log_bytes.set(host.log_bytes.get() + bytes);
    let value = to_json(entry);
    let text = match &value {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    host.log.borrow_mut().push(value);
    each_line(&text, |line, cut| host.line(console::Entry::Log(line), cut));
    Ok(Data::Undefined)
}

/// Calls `done` with each console line of `text` and whether that line was cut, one at a time.
pub fn each_line(text: &str, mut done: impl FnMut(String, bool)) {
    let mut pending = console::Pending::default();
    pending.write(text, &mut done);
    pending.end_line(done);
}

/// The `$` object: `$.write(...values)` writes the values to the Script Console as `String(value)`
/// gives them, one after another, and `$.writeln(...values)` does the same and ends the line.
/// `$.evalFile(file[, timeout])` runs a file and gives its last value, `$.fileName` is the file the
/// code reading it is in ([`Host::file_name_at`]) and `$.includePath` the `#includepath` list. Its
/// other members are [`dollar::members`].
pub fn dollar_object(link: &Link, info: dollar::RunInfo, localization: &Rc<vectorcraft_js::Localization>) -> Vec<(String, HostItem)> {
    let writer = |end: bool| {
        let l = link.clone();
        HostItem::TextFunction(function(move |a| {
            let h = current(&l)?;
            let text: String = a.iter().map(|d| if let Data::String(s) = d { s.as_str() } else { "" }).collect();
            h.charge_call(text.len() as u64 + 2)?;
            bump(&h.counts.console_writes);
            h.write(&text, end);
            Ok(Data::Undefined)
        }))
    };
    let getter = |read: fn(&include::Files) -> String| {
        let l = link.clone();
        HostItem::Getter(function(move |_| {
            let h = current(&l)?;
            let text = read(&h.files.borrow());
            h.charge_call(text.len() as u64 + 2)?;
            Ok(Data::String(text))
        }))
    };
    let file_name = {
        let l = link.clone();
        HostItem::SiteGetter(Rc::new(move |site| {
            let h = current(&l)?;
            let text = h.file_name_at(site);
            h.charge_call(text.len() as u64 + 2)?;
            Ok(Data::String(text))
        }))
    };
    let eval_file = {
        let (l, end, strict) = (link.clone(), link.clone(), link.clone());
        HostItem::Evaluator {
            source: function(move |a| eval_file(&*current(&l)?, a)),
            end: Rc::new(move || {
                if let Ok(h) = current(&end) {
                    h.files.borrow_mut().end_eval();
                }
            }),
            strict_writes: Rc::new(move || current(&strict).ok().and_then(|h| h.eval_strict.get())),
            site: true,
        }
    };
    let mut items = vec![
        ("write".into(), writer(false)),
        ("writeln".into(), writer(true)),
        ("evalFile".into(), eval_file),
        ("fileName".into(), file_name),
        ("includePath".into(), getter(include::Files::include_path)),
    ];
    items.extend(dollar::members(link, info, localization));
    items
}

/// `$.evalFile(file[, timeout])`: the source of the file that `file` names, with its preprocessor
/// lines read, which the interpreter then runs. `file` is a `File`
/// (<https://theiviaxx.github.io/photoshop-docs/Core/$/evalFile.html>), or a path, which is relative
/// to the file being run (for a call in a module the script imported, that module's file).
/// `timeout`, in milliseconds, is taken and not waited on: the file is read at once. `args` starts
/// with the call's place, as [`HostItem::Evaluator`] gives it with `site`.
pub fn eval_file(host: &Host, mut args: Vec<Data>) -> std::result::Result<Data, HostError> {
    let tag = match args.first() {
        Some(Data::Number(n)) if args.len() >= 3 => *n as u32,
        _ => vectorcraft_js::UNKNOWN_SOURCE,
    };
    args.drain(..3.min(args.len()));
    let module_dir = host.module_dir_at(tag);
    let given = args.first().and_then(|d| match d {
        Data::String(s) => Some((s.as_str(), include::PathFrom::Text)),
        d => vectorcraft_js::file_ref_path(d).map(|p| (p, include::PathFrom::File)),
    });
    let Some((path, from)) = given.filter(|(p, _)| !p.is_empty()) else {
        return Err(HostError::Type(EVAL_NO_PATH.to_string()));
    };
    match args.get(1) {
        None | Some(Data::Undefined) => {}
        Some(Data::Number(ms)) if ms.is_finite() && *ms >= 0.0 => {}
        Some(Data::Number(_)) => return Err(HostError::Range(EVAL_TIMEOUT.to_string())),
        Some(_) => return Err(HostError::Type(EVAL_TIMEOUT.to_string())),
    }
    if args.len() > 2 {
        return Err(HostError::Type(EVAL_ARGUMENTS.to_string()));
    }
    host.charge_call(path.len() as u64 + 2)?;
    let expanded = host.files.borrow_mut().eval_file(path, from, module_dir).map_err(|f| {
        let message = if f.line > 0 { format!("{}:{}:{}: {}", f.file, f.line, f.column, f.message) } else { f.message };
        let error = match f.kind {
            include::FailKind::Limit => HostError::Abort(message),
            include::FailKind::Syntax => HostError::Syntax(message),
            include::FailKind::Error => HostError::Error(message),
        };
        if f.line > 0 { host.placed(error, f.file, f.line, f.column) } else { error }
    })?;
    // A file without preprocessor lines is parsed here first, so its syntax error names its place.
    let options = host.files.borrow().options();
    if let Err(e) = vectorcraft_js::parse(&expanded.source, &options) {
        host.files.borrow_mut().end_eval();
        let (_, file, line, column) = expanded.map.locate(e.line, e.column);
        let message = format!("{file}:{line}:{column}: {}", e.message);
        return Err(host.placed(HostError::Syntax(message), file, line, column));
    }
    host.eval_maps.borrow_mut().push(expanded.map);
    host.eval_strict.set(expanded.strict);
    Ok(Data::String(expanded.source))
}

pub fn function(f: impl Fn(Vec<Data>) -> std::result::Result<Data, HostError> + 'static) -> HostFunction {
    Rc::new(f)
}

/// A plain-words kind of a run's failure, as the report gives it.
pub fn kind_id(kind: &RunErrorKind) -> &'static str {
    match kind {
        RunErrorKind::Syntax => "syntax",
        RunErrorKind::Thrown => "thrown",
        RunErrorKind::Limit(LimitKind::Interrupted) => "stopped",
        RunErrorKind::Limit(_) => "limit",
        RunErrorKind::Internal => "internal",
    }
}

/// `e`'s message, with what to do about a failure that comes from a script written for another
/// program. A message the script supplied itself ([`RunError::authored`]) is given as it is.
pub fn explained(e: &RunError) -> String {
    const HOST_OBJECTS: &[&str] = &["BridgeTalk"];
    let message = &e.message;
    let first = message.strip_prefix("ReferenceError: ").and_then(|m| m.split_whitespace().next());
    let names_host_object = first.is_some_and(|f| HOST_OBJECTS.contains(&f));
    if e.kind == RunErrorKind::Thrown && !e.authored && names_host_object {
        format!("{message} (scripts here use the `vc` object; objects other applications give their scripts are not available)")
    } else {
        message.to_string()
    }
}

/// The module `specifier` names for the module `referrer` of the run of `host`, read through the
/// run's files. Its source map is kept with the maps of the sources the run evaluates, in the order
/// the modules are read, which is the order of their sources' tags.
pub fn load_module(host: &Host, referrer: &str, specifier: &str) -> std::result::Result<LoadedModule, LoadError> {
    let (key, read) = host.files.borrow_mut().module(referrer, specifier)?;
    let source = read.map(|(text, map)| {
        let mut maps = host.eval_maps.borrow_mut();
        host.module_maps.borrow_mut().insert(maps.len(), key.clone());
        maps.push(map);
        drop(maps);
        host.disk.borrow_mut().saw_code(&text.encode_utf16().collect::<Vec<u16>>());
        text
    });
    Ok(LoadedModule { key, source })
}

/// The error of a run that stopped in its preprocessor lines (`f`), as the realm gives its own.
pub fn preprocessor_error(f: include::Failure) -> (RunError, Option<Arc<str>>) {
    let (kind, message) = match f.kind {
        include::FailKind::Syntax if f.line > 0 => {
            (RunErrorKind::Syntax, format!("SyntaxError: {} (line {}, column {})", f.message, f.line, f.column))
        }
        include::FailKind::Syntax => (RunErrorKind::Syntax, format!("SyntaxError: {}", f.message)),
        include::FailKind::Error => (RunErrorKind::Thrown, format!("Error: {}", f.message)),
        include::FailKind::Limit => (RunErrorKind::Limit(LimitKind::Host), f.message),
    };
    let file = (f.index > 0).then_some(f.file);
    (RunError { kind, message, line: f.line, column: f.column, authored: false }, file)
}

/// `e`, the error `realm` raised in the run of `host`, at the line and column of the file it is in,
/// with that file's name unless it is the run's own script.
pub fn located(host: &Host, realm: &Realm, e: &RunError) -> (RunError, Option<Arc<str>>) {
    // An error `$.evalFile` raised for a file it could not run, and no script caught, is at that
    // file's place.
    if let Some((file, line, column)) = realm.error_mark().and_then(|m| host.eval_failures.borrow().get(m as usize).cloned()) {
        let message = if e.kind == RunErrorKind::Syntax { relocated(&e.message, e.line, e.column, line, column) } else { e.message.clone() };
        return (RunError { kind: e.kind.clone(), message, line, column, authored: e.authored }, Some(file));
    }
    placed(host, e, realm.error_source(), realm.error_tag())
}

/// `e`, raised at its line and column of the source `source` with tag `tag` ([`Realm::source_of`]
/// and [`Realm::error_tag`]), at the line and column of the file it is in, with that file's name
/// unless it is the run's own script.
pub fn placed(host: &Host, e: &RunError, source: u32, tag: u32) -> (RunError, Option<Arc<str>>) {
    let map = |m: &include::SourceMap| {
        let (index, file, line, column) = m.locate(e.line, e.column);
        let message = if e.kind == RunErrorKind::Syntax { relocated(&e.message, e.line, e.column, line, column) } else { e.message.clone() };
        (RunError { kind: e.kind.clone(), message, line, column, authored: e.authored }, index, file)
    };
    if e.line == 0 {
        return (e.clone(), None);
    }
    // An error in code from a source whose map is not at hand, such as code that `eval` compiled,
    // is given without a place.
    let unplaced = || (RunError { line: 0, column: 0, ..e.clone() }, None);
    match source {
        0 => {
            let (e, index, file) = map(&host.script_map.borrow());
            (e, (index > 0).then_some(file))
        }
        n if n != vectorcraft_js::UNKNOWN_SOURCE => match host.eval_maps.borrow().get(n as usize - 1) {
            Some(m) => {
                let (e, _, file) = map(m);
                (e, Some(file))
            }
            None => unplaced(),
        },
        // Code an earlier run of the named engine compiled, such as a function it defined, is at
        // its place in that run's files: the run's script, a file it included, or a file
        // `$.evalFile` gave. A script given as text is named by that run's name.
        _ => {
            let maps = host.kept_maps.borrow();
            let kept = maps.as_ref().map(|k| k.borrow());
            match kept.as_ref().and_then(|k| k.get(tag)) {
                Some(kept) => {
                    let (e, index, file) = map(&kept.map);
                    let file = match &kept.script {
                        Some(name) if index == 0 && file.is_empty() => name.clone(),
                        _ => file,
                    };
                    (e, Some(file))
                }
                None => unplaced(),
            }
        }
    }
}

/// A syntax error's `message`, which ends with its place `(line L, column C)`, with the place
/// given as `line`, `column`.
pub fn relocated(message: &str, old_line: u32, old_column: u32, line: u32, column: u32) -> String {
    let old = format!(" (line {old_line}, column {old_column})");
    match message.strip_suffix(&old) {
        Some(m) => format!("{m} (line {line}, column {column})"),
        None => message.to_string(),
    }
}

pub const LOG_FULL: &str = "vc.log: the log of this run is full";

pub const EVAL_NO_PATH: &str = "$.evalFile requires a file path";

pub const EVAL_TIMEOUT: &str = "$.evalFile: the timeout must be a finite number of milliseconds, 0 or more";

pub const EVAL_ARGUMENTS: &str = "$.evalFile: takes a file path and a timeout";

/// The promises `realm`'s run rejected and left without a handler, each with its reason and, when
/// known, the line, column and file it was rejected at.
pub fn rejections_report(host: &Host, realm: &Realm) -> Vec<Value> {
    let mut out = Vec::new();
    for r in realm.unhandled_rejections() {
        let e = RunError { kind: RunErrorKind::Thrown, message: r.message.clone(), line: r.line, column: r.column, authored: r.authored };
        let (e, file) = placed(host, &e, realm.source_of(r.tag), r.tag);
        let mut o = json!({
            "message": e.message,
            "messageOrigin": if e.authored { "script" } else { "built-in" },
            "line": e.line,
            "column": e.column,
        });
        if let (Some(file), Some(map)) = (file, o.as_object_mut()) {
            map.insert("file".into(), json!(&*file));
        }
        out.push(o);
    }
    out
}

/// The report of a run that failed; `file` is the included file the error is in.
pub fn failure_report(name: &str, e: &RunError, file: Option<&str>, host: &Host, fuel_left: u64, fuel_used: u64) -> Value {
    let mut report = json!({
        "ok": false,
        "kind": kind_id(&e.kind),
        "message": explained(e),
        "messageOrigin": if e.authored { "script" } else { "built-in" },
        "name": name,
        "line": e.line,
        "column": e.column,
        "written": host.written.borrow().paths,
        "log": *host.log.borrow(),
        "fuelLeft": fuel_left,
        "fuelUsed": fuel_used,
        "hostCalls": host.calls.get(),
    });
    host.more_written(&mut report);
    if let (Some(file), Some(o)) = (file, report.as_object_mut()) {
        o.insert("file".into(), json!(file));
    }
    report
}

/// How the run that failed with `kind` ended, as its console end line gives it.
pub fn ending(kind: &RunErrorKind) -> console::Ending {
    match kind {
        RunErrorKind::Syntax | RunErrorKind::Thrown => console::Ending::Error,
        RunErrorKind::Limit(LimitKind::Fuel) => console::Ending::Fuel,
        RunErrorKind::Limit(LimitKind::Host) => console::Ending::HostLimit,
        RunErrorKind::Limit(LimitKind::Interrupted) => console::Ending::Stopped,
        RunErrorKind::Limit(_) => console::Ending::Limit,
        RunErrorKind::Internal => console::Ending::Internal,
    }
}

/// The error of the failed run `report` describes, as its console lines give it; `name` is the
/// run's name in those lines ([`console::line_name`]).
pub fn error_text(name: &str, report: &Value) -> String {
    let (line, column) = (report["line"].as_u64().unwrap_or(0), report["column"].as_u64().unwrap_or(0));
    let message = report["message"].as_str().unwrap_or_default();
    match report["file"].as_str() {
        Some(file) if line > 0 => format!("{name}: {file}:{line}:{column}: {message}"),
        _ if line > 0 => format!("{name}:{line}:{column}: {message}"),
        _ => format!("{name}: location unavailable: {message}"),
    }
}

/// The console lines of the error of the failed run `report` describes, each as the console keeps
/// it, cut to its limit.
pub fn error_lines(report: &Value) -> Vec<String> {
    let name = console::line_name(report["name"].as_str().unwrap_or_default());
    let mut lines = vec![];
    each_line(&error_text(&name, report), |line, _| lines.push(line));
    lines
}

/// The text of a failed run's error.
pub fn failure_text(report: &Value) -> String {
    let (before, after) = failure_frame(report);
    format!("{before}{}{after}", report["message"].as_str().unwrap_or_default())
}

/// The text of a failed run's error before its message and after it.
pub fn failure_frame(report: &Value) -> (String, String) {
    let s = |k: &str| report[k].as_str().unwrap_or_default();
    let (line, column) = (report["line"].as_u64().unwrap_or(0), report["column"].as_u64().unwrap_or(0));
    let at = match report["file"].as_str() {
        Some(file) if line > 0 => format!(": line {line}, column {column} of {file}"),
        _ if line > 0 => format!(": line {line}, column {column}"),
        _ => String::new(),
    };
    let written = report["written"].as_array().map_or(0, Vec::len);
    let kept = if written > 0 {
        let paths: Vec<&str> = report["written"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        format!(" (these files stay written: {})", paths.join(", "))
    } else {
        String::new()
    };
    (format!("{}{at}: ", s("name")), format!(" ({}){kept}", s("kind")))
}

/// The error that ends a run when the point changes waiting at the end of its script cannot be
/// written.
pub fn end_flush_error(e: HostError) -> RunError {
    let message = match e {
        HostError::Error(m) | HostError::Type(m) | HostError::Range(m) | HostError::Syntax(m) | HostError::Abort(m) => m,
        HostError::Marked { error, .. } | HostError::Authored(error) => return end_flush_error(*error),
        HostError::Thrown(d) => to_json(&d).to_string(),
        HostError::Limit(kind) => format!("limit reached: {kind:?}"),
        HostError::Wait => "a host function waited for its result where the run cannot pause".into(),
    };
    RunError { kind: RunErrorKind::Limit(LimitKind::Host), message, line: 0, column: 0, authored: false }
}
