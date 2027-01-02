//! What the dialogs and panels of this crate use of the app's `control`.

use serde_json::Value;
use vectorcraft_engine::cmd::ParamsPlace;

/// The place of member `key`, holding `v`, of an object at `place`, and whether it names a file or a folder
/// there ([`ParamsPlace::member`]). `field` is what the object says its `value` is ([`value_name`]): the `value` of a
/// dialog field (`{field, value}`, `ui.dialog.set`) is read as the param that field names, and the `value` of
/// `prefs.set` as the preference its `key` names. Where keys are names
/// ([`ParamsPlace::holds_names`]: external references in `xrefPaths`, a data set's variables), `field`
/// and `value` are names as any other key is. A URL names no file where one
/// is taken as well as a file ([`ParamsPlace::takes_web_link`]), the JavaScript Files dialog's `file` too.
/// A dialog field of [`DIALOG_PATHS`] and a folder preference's
/// ([`vectorcraft_engine::cmd::prefscmds::names_a_folder`]), also among the `values` of `prefs.set`, name a file or a
/// folder too.
pub fn path_member(place: ParamsPlace, field: Option<&str>, key: &str, v: &Value, carried: Option<ParamsPlace>) -> (ParamsPlace, bool) {
    let field = field.filter(|_| key == "value" && !place.holds_names());
    let (below, location) = place.member(field.unwrap_or(key), carried);
    let takes_link = place.takes_web_link(key) || field == Some("file");
    let link = takes_link && v.as_str().is_some_and(vectorcraft_engine::cmd::links::is_url);
    let folder_pref = |f: &str| v.as_str().is_some_and(|v| vectorcraft_engine::cmd::prefscmds::names_a_folder(f, v));
    let dialog_path = field.is_some_and(|f| DIALOG_PATHS.contains(&f) || folder_pref(f));
    let set_folder = place.sets_preferences() && folder_pref(key);
    (below, dialog_path || set_folder || (location.is_some() && !link))
}

/// What the object with the members `fields` at `place` says its `value` is, for [`path_member`]: the dialog field its
/// `field` names, or in the params of `prefs.set` the preference its `key` names.
pub fn value_name(place: ParamsPlace, fields: &serde_json::Map<String, Value>) -> Option<&str> {
    fields.get(if place.sets_preferences() { "key" } else { "field" }).and_then(Value::as_str)
}

/// The dialog fields that name files or a folder and are no command's param: the cutter connection's file
/// or device, the folder searched for missing links or fonts, the files picked for them, an effect's
/// texture file and the Print dialog's PPD file.
pub const DIALOG_PATHS: [&str; 6] = ["chosen", "devicePath", "picks", "ppd.path", "searchFolder", "texturePath"];

/// May the request being served read `path`? Under an automation read root (a control client's
/// request), `ui.inspect` leaves out a path outside the root, as `ui.menu.list` leaves out a recent
/// file or a listed script outside it. Another platform's absolute path
/// ([`vectorcraft_engine::file_access::written_elsewhere`]) is never readable under a read root.
pub fn readable(path: &str) -> bool {
    !vectorcraft_engine::file_access::written_elsewhere(path) && vectorcraft_engine::file_access::check_read(path).is_ok()
}

/// Is `s` a path the request may not read, written as an absolute path (either separator, with or
/// without a drive) or a `file:` URL ([`file_url_path`])? Under a read root, a `file:` URL that names
/// another host is never readable.
fn unreadable_absolute(s: &str) -> bool {
    match file_url_path(s) {
        Some(path) => !readable_url_path(path),
        None => {
            let absolute = s.starts_with(['/', '\\']) || matches!(s.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic());
            absolute && !readable(s)
        }
    }
}

/// Is `s` written as a path that the request may not read: an absolute path or a `file:` URL
/// ([`unreadable_absolute`]), as written or with surrounding whitespace trimmed, `~` or a path under
/// it, or a path that starts with `.` or `..` and a separator? It is checked as the file access check
/// reads it, relative to the working folder. Other text with a separator (`a/b`) stays.
pub fn unreadable_path_like(s: &str) -> bool {
    if unreadable_absolute(s) || unreadable_absolute(s.trim()) {
        return true;
    }
    let t = s.trim_start();
    let relative = t.trim_end() == "~" || ["~/", "~\\", "./", ".\\", "../", "..\\"].iter().any(|p| t.starts_with(p));
    relative && !readable_value(s)
}

/// May the request read the path `s` names, a path or a `file:` URL ([`file_url_path`])?
pub fn readable_value(s: &str) -> bool {
    match file_url_path(s) {
        Some(path) => readable_url_path(path),
        None => readable(s),
    }
}

/// May the request read the local path a `file:` URL names ([`file_url_path`])? A URL that names
/// another host may be read only without a read root in force.
fn readable_url_path(path: Option<String>) -> bool {
    match path {
        Some(path) => readable(&path),
        None => vectorcraft_engine::file_access::current().is_none(),
    }
}

/// The local path that `s` names when it is a `file:` URL, with the scheme in any case and its `%XX`
/// escapes decoded: `Some(None)` for a URL that names another host (`file://host/share`).
/// `file:///C:/x` names `C:/x`.
pub fn file_url_path(s: &str) -> Option<Option<String>> {
    let rest = s.get(..5).filter(|scheme| scheme.eq_ignore_ascii_case("file:")).map(|_| &s[5..])?;
    let Some(rest) = rest.strip_prefix("//") else { return Some(Some(percent_decoded(rest))) };
    let rest = if rest.get(..9).is_some_and(|host| host.eq_ignore_ascii_case("localhost")) { &rest[9..] } else { rest };
    if !rest.starts_with('/') {
        return Some(None);
    }
    let path = match rest.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => &rest[1..],
        _ => rest,
    };
    Some(Some(percent_decoded(path)))
}

/// `s` with `%XX` escapes decoded, as the SVG importer decodes an href.
pub fn percent_decoded(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        let hex = tail
            .get(..2)
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) if b == b'%' => {
                out.push(v);
                rest = tail.get(2..).unwrap_or_default();
            }
            _ => {
                out.push(b);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Takes out of the params of a recorded step running `command` the paths the request may not read:
/// the folder preferences' values [`leave_out_unreadable_pref_steps`] takes out, and what
/// [`leave_out_unreadable_params`] takes out, each in one pass over the params.
pub fn leave_out_unreadable_step(command: &str, params: &mut serde_json::Map<String, Value>) {
    leave_out_unreadable_pref_steps(command, params);
    leave_out_unreadable_params(params, ParamsPlace::of(command));
}

/// Takes out of the params of a step running `command` the folder preferences' values the request
/// may not read ([`shows_folder`]): in a `prefs.set` step, given as `{key, value}` or in `values`; in
/// a `command.batch` step, the same in each of its commands, at any depth.
fn leave_out_unreadable_pref_steps(command: &str, params: &mut serde_json::Map<String, Value>) {
    match command {
        "prefs.set" => {
            if let Some(Value::Object(values)) = params.get_mut("values") {
                leave_out_unreadable_folders(values);
            }
            if let (Some(key), Some(value)) = (params.get("key").and_then(Value::as_str), params.get("value").and_then(Value::as_str))
                && !shows_folder(key, value)
            {
                params.remove("value");
            }
        }
        "command.batch" => {
            for step in params.get_mut("commands").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
                let command = step.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
                if let Some(Value::Object(params)) = step.get_mut("params") {
                    leave_out_unreadable_pref_steps(&command, params);
                }
            }
        }
        _ => {}
    }
}

/// Takes out of a recorded step's params at `place`, at any depth (the commands of a `command.batch`
/// step), the paths the request may not read: the value of a path param as the command reads it
/// ([`ParamsPlace`]: `path`, `file`, `diffPath`, `destinationFolder` and the like, but not a key that
/// names part of the document in that command), a dialog field's `value` as its `field` names it
/// ([`path_member`]), each path of a list under such a param, and under any other param, as a key too,
/// a string written as a path ([`unreadable_path_like`]). A web link where one is taken, a choice or a
/// switch whose name ends like a path param's (`alignToPath`, `linksFolder`) stays, and so does an empty
/// or blank value, which names no path.
fn leave_out_unreadable_params(params: &mut serde_json::Map<String, Value>, place: ParamsPlace) {
    let shown = |p: &str| p.trim().is_empty() || readable_value(p);
    let carried = ParamsPlace::carried(params);
    let field = value_name(place, params).map(str::to_owned);
    params.retain(|key, v| {
        !unreadable_path_like(key)
            && match v.as_str() {
                Some(p) => !unreadable_path_like(p) && !(path_member(place, field.as_deref(), key, v, carried).1 && !shown(p)),
                None => true,
            }
    });
    let carried = ParamsPlace::carried(params);
    for (key, v) in params.iter_mut() {
        let (below, names_file) = path_member(place, field.as_deref(), key, v, carried);
        if let Value::Array(paths) = v
            && names_file
        {
            paths.retain(|p| p.as_str().is_none_or(shown));
        }
        leave_out_unreadable_values(v, below);
    }
}

/// [`leave_out_unreadable_params`] on each object `v`, found at `place`, holds, and a string written
/// as a path that the request may not read ([`unreadable_path_like`]) taken out of each list.
fn leave_out_unreadable_values(v: &mut Value, place: ParamsPlace) {
    match v {
        Value::Object(fields) => leave_out_unreadable_params(fields, place),
        Value::Array(items) => {
            items.retain(|item| !item.as_str().is_some_and(unreadable_path_like));
            let step = ParamsPlace::step(items);
            for (i, item) in items.iter_mut().enumerate() {
                leave_out_unreadable_values(item, place.item(i, step));
            }
        }
        _ => {}
    }
}

/// Takes out of `prefs` the folder preferences
/// ([`vectorcraft_engine::cmd::prefscmds::FOLDER_PREFS`]) the request may not read ([`shows_folder`]), and
/// the records of who chose a folder ([`vectorcraft_engine::cmd::prefscmds::CONFINED_FOLDERS`]) for every request.
pub fn leave_out_unreadable_folders(prefs: &mut serde_json::Map<String, Value>) {
    for key in vectorcraft_engine::cmd::prefscmds::CONFINED_FOLDERS {
        prefs.remove(key);
    }
    for key in vectorcraft_engine::cmd::prefscmds::FOLDER_PREFS {
        if prefs.get(key).and_then(Value::as_str).is_some_and(|written| !shows_folder(key, written)) {
            prefs.remove(key);
        }
    }
}

/// May the request see `written` as the value of preference `key`? Yes unless it names a folder
/// ([`vectorcraft_engine::cmd::prefscmds::names_a_folder`]: an empty value and a scratch disk choice
/// do not) that the request may not read as written, or trimmed as the app uses it, also as a `file:`
/// URL ([`readable_value`]).
fn shows_folder(key: &str, written: &str) -> bool {
    !vectorcraft_engine::cmd::prefscmds::names_a_folder(key, written) || (readable(written) && readable_value(written.trim()))
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{ParamsPlace, Value};

    /// `leave_out_unreadable_params` of this module.
    pub fn leave_out_unreadable_params(params: &mut serde_json::Map<String, Value>, place: ParamsPlace) {
        super::leave_out_unreadable_params(params, place)
    }

    /// `unreadable_absolute` of this module.
    pub fn unreadable_absolute(s: &str) -> bool {
        super::unreadable_absolute(s)
    }
}
