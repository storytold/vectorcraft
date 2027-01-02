use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use craft::automation::{ControlRequest, Reply};

use super::handle;
use crate::{Services, VectorcraftApp};
use vectorcraft_ui_dialogs::control::testing::{leave_out_unreadable_params, unreadable_absolute};

include!("../tests/support/control/tests.rs");

/// A reply hides a hidden library's id and path at every occurrence, in an error that wraps them in
/// spaces, brackets or quotes, follows them with more path text, or quotes the path with `{:?}`.
#[test]
fn a_reply_hides_a_hidden_library_whatever_surrounds_it() {
    let path = std::env::temp_dir().join("vc-named-reply").join("b.svg").to_string_lossy().into_owned();
    let id = format!("loaded/{path}");
    let hidden = hiding(&[(&id, "loaded/b.svg")], &[]);
    let mut reply = json!({"ok": false, "error": format!("can't add ( {id} ) or '{id}', from {path}; also {id}.bak and {path:?}")});
    hide_under_a_root("named-reply", &mut reply, &hidden);
    assert_eq!(reply["error"], "can't add ( loaded/b.svg ) or 'loaded/b.svg', from b.svg; also loaded/b.svg.bak and \"b.svg\"", "{reply}");
}

/// The absolute path of a written file that the request named by a relative path stays in the reply,
/// and where hiding cut it to its name, the reply gives the path as the request did.
#[test]
fn a_reply_keeps_a_relative_path_it_was_given() {
    let given = ["out/errors.txt".to_string()];
    let absolute = std::path::absolute("out/errors.txt").unwrap();
    let other = std::path::absolute("other/errors.txt").unwrap();
    let mut reply = json!({"ok": true, "result": {"errorLogPath": absolute.to_string_lossy(), "path": other.to_string_lossy()}});
    let kept = super::kept_written_paths(&reply, &given);
    assert_eq!(kept, [("/result/errorLogPath".to_string(), given[0].clone())]);
    // A path given in the reply's own form comes before a relative one.
    let both = [given[0].clone(), absolute.to_string_lossy().into_owned()];
    assert_eq!(super::kept_written_paths(&reply, &both), [("/result/errorLogPath".to_string(), both[1].clone())]);
    super::restore_written_paths(&mut reply, kept.clone());
    assert_eq!(reply["result"]["errorLogPath"], json!(absolute.to_string_lossy()));
    reply["result"]["errorLogPath"] = json!("errors.txt");
    super::restore_written_paths(&mut reply, kept);
    assert_eq!(reply["result"]["errorLogPath"], json!(given[0]));
}

/// A [`super::Hiding`] with `hidden` ids, each with its shown id, and `readable` ids.
fn hiding(hidden: &[(&str, &str)], readable: &[&str]) -> super::Hiding {
    let mut hidden: Vec<(String, String)> = hidden.iter().map(|(id, shown)| (id.to_string(), shown.to_string())).collect();
    hidden.sort_by_key(|(id, _)| std::cmp::Reverse(id.len()));
    super::Hiding { hidden, readable: readable.iter().map(|id| id.to_string()).collect(), ..Default::default() }
}

/// [`super::hide_library_ids`] on `reply`, under a read root made for `tag`.
fn hide_under_a_root(tag: &str, reply: &mut Value, hidden: &super::Hiding) {
    let root = crate::tests_folder::Folder::new(&format!("{tag}-root"));
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || super::hide_library_ids(reply, hidden));
}

/// Encoded file data in a reply, a base64 string under `dataBase64`, `pngBase64`, `thumbnailBase64`
/// or `thumbnail` (a library item's or a PDF page's PNG), stays as it is when it holds a hidden
/// library's path. Text that is not base64 under such a key, an object or a list under it, and any
/// other key ending in `Base64` are searched.
#[test]
fn a_reply_keeps_encoded_data_that_holds_a_hidden_path() {
    let hidden = hiding(&[("loaded/assets/icon", "loaded/icon")], &[]);
    let data = "QUJ+assets/iconREVGxQQ==";
    let mut reply = json!({"ok": true, "result": {
        "graphics": [{"name": "a", "thumbnail": data}, {"name": "b", "thumbnail": "assets/icon.png"}],
        "files": [{"name": "a.png", "dataBase64": data, "pngBase64": "assets/icon.png", "thumbnailBase64": data}],
        "status": "from assets/icon",
        "dataBase64": {"note": "from assets/icon"},
        "pngBase64": ["from assets/icon"],
        "otherBase64": data,
    }});
    hide_under_a_root("base64", &mut reply, &hidden);
    let files = &reply["result"]["files"][0];
    assert_eq!((&files["dataBase64"], &files["thumbnailBase64"]), (&json!(data), &json!(data)), "{reply}");
    assert_eq!(files["pngBase64"], "icon.png", "{reply}");
    let graphics = &reply["result"]["graphics"];
    assert_eq!((&graphics[0]["thumbnail"], &graphics[1]["thumbnail"]), (&json!(data), &json!("icon.png")), "{reply}");
    assert_eq!(reply["result"]["status"], "from icon", "{reply}");
    assert_eq!(reply["result"]["dataBase64"]["note"], "from icon", "{reply}");
    assert_eq!(reply["result"]["pngBase64"][0], "from icon", "{reply}");
    assert_eq!(reply["result"]["otherBase64"], "QUJ+iconREVGxQQ==", "{reply}");
}

/// A hidden path followed by more text stays only when the longer text is another loaded library's
/// id: text after the path that the request may read, a `..` part and the part of the path before a
/// space do not keep it.
#[test]
fn a_reply_keeps_a_hidden_path_only_inside_a_known_library_id() {
    let base = crate::tests_folder::Folder::new("continuation");
    let root = base.join("in");
    std::fs::create_dir_all(&root).unwrap();
    let hidden_path = base.join("in x").join("b.svg").to_string_lossy().into_owned();
    let other = base.join("outside").join("b.svg").to_string_lossy().into_owned();
    let known = format!("loaded/{other}{}sub.svg", std::path::MAIN_SEPARATOR);
    let hidden = hiding(&[(&format!("loaded/{hidden_path}"), "loaded/b.svg"), (&format!("loaded/{other}"), "loaded/b.svg (2)")], &[&known]);
    let up = ["", "..", "..", "in", "a.svg"].join(std::path::MAIN_SEPARATOR_STR);
    let mut reply = json!({"error": format!("kept {hidden_path}.bak, {other}{up} and {known}")});
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&root], &[]).unwrap();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || super::hide_library_ids(&mut reply, &hidden));
    assert_eq!(reply["error"], json!(format!("kept b.svg.bak, b.svg (2){up} and {known}")), "{reply}");
    // A readable library's id with a space after the hidden part stays whole.
    // A readable id with a `..` part does not keep the hidden part.
    let hidden = hiding(&[("loaded//art/in", "loaded/in")], &["loaded//art/in work/a.svg", "loaded//art/in/../ok/c.svg"]);
    let mut reply = json!({"error": "x loaded//art/in work/a.svg, /art/in work/a.svg and /art/in work; /art/in/../ok/c.svg"});
    hide_under_a_root("space-continuation", &mut reply, &hidden);
    assert_eq!(reply["error"], "x loaded//art/in work/a.svg, /art/in work/a.svg and in work; in/../ok/c.svg", "{reply}");
}

/// A readable library's id that holds a hidden absolute path after its start stays whole: with and
/// without its `loaded/`, in a `file:` URL and with `%XX` escapes, in any case with matching in any
/// case. The hidden path on its own, and followed by other path text, is still hidden.
#[test]
fn a_reply_keeps_a_readable_id_that_holds_a_hidden_path_inside() {
    let hidden = hiding(&[("loaded//libs/Kit.gpl", "loaded/Kit.gpl")], &["loaded//project/libs/Kit.gpl"]);
    let text = "loaded//project/libs/Kit.gpl, /project/libs/Kit.gpl, file:///project/libs/Kit.gpl and file:///project%2Flibs/Kit.gpl; /libs/Kit.gpl and /libs/Kit.gpl.bak";
    for fold in [false, true] {
        let mut reply = json!({"error": text});
        super::replace_in_value(&mut reply, &super::Rewrite { pairs: super::hidden_text(&hidden), hiding: &hidden, fold });
        let kept = "loaded//project/libs/Kit.gpl, /project/libs/Kit.gpl, file:///project/libs/Kit.gpl and file:///project%2Flibs/Kit.gpl";
        assert_eq!(reply["error"], json!(format!("{kept}; Kit.gpl and Kit.gpl.bak")), "fold {fold}: {reply}");
    }
    let mut reply = json!({"error": "LOADED//PROJECT/LIBS/KIT.GPL and file://LocalHost/project/libs/Kit.gpl"});
    super::replace_in_value(&mut reply, &super::Rewrite { pairs: super::hidden_text(&hidden), hiding: &hidden, fold: true });
    assert_eq!(reply["error"], "LOADED//PROJECT/LIBS/KIT.GPL and file://LocalHost/project/libs/Kit.gpl", "{reply}");
    // The readable id's path after a drive or in a URL that names another host is another path.
    for text in ["C:/project/libs/Kit.gpl", "file://remote/project/libs/Kit.gpl"] {
        let mut reply = json!({"error": text});
        super::replace_in_value(&mut reply, &super::Rewrite { pairs: super::hidden_text(&hidden), hiding: &hidden, fold: false });
        assert!(!reply["error"].as_str().unwrap_or_default().contains("/libs/Kit.gpl"), "{text}: {reply}");
    }
    // The readable id's path after a character that can continue a path name ends another path.
    for text in
        ["/a+/project/libs/Kit.gpl", "/a@/project/libs/Kit.gpl", "a=/project/libs/Kit.gpl", "/a!/project/libs/Kit.gpl", "/a%2B/project/libs/Kit.gpl"]
    {
        for fold in [false, true] {
            let mut reply = json!({"error": text});
            super::replace_in_value(&mut reply, &super::Rewrite { pairs: super::hidden_text(&hidden), hiding: &hidden, fold });
            assert!(!reply["error"].as_str().unwrap_or_default().contains("/libs/Kit.gpl"), "{text}, fold {fold}: {reply}");
        }
    }
    // Written with its `loaded/`, the readable id stays after `=` too.
    let mut reply = json!({"error": "key=loaded//project/libs/Kit.gpl"});
    super::replace_in_value(&mut reply, &super::Rewrite { pairs: super::hidden_text(&hidden), hiding: &hidden, fold: false });
    assert_eq!(reply["error"], "key=loaded//project/libs/Kit.gpl", "{reply}");
}

/// With matching in any case (as on Windows), a hidden path written in other letter cases is hidden
/// too; a path in a `file:` URL with `%XX` escapes is hidden on every platform, the whole URL shown as
/// the file name.
#[test]
fn a_reply_hides_a_path_in_any_case_and_escaped() {
    let hidden = hiding(&[("loaded/C:/Libs/My Swatches/b.svg", "loaded/b.svg")], &[]);
    let mut reply = json!({"error": "from c:/LIBS/my swatches/B.SVG and file:///C:/Libs/My%20Swatches/b.svg"});
    let pairs = super::hidden_text(&hidden);
    let rewrite = super::Rewrite { pairs, hiding: &hidden, fold: true };
    super::replace_in_value(&mut reply, &rewrite);
    assert_eq!(reply["error"], "from b.svg and b.svg", "{reply}");
    // Two libraries whose paths differ only in letter case keep their own ids.
    let two = hiding(&[("loaded//libs/b.svg", "loaded/b.svg"), ("loaded//libs/B.svg", "loaded/B.svg")], &[]);
    let mut reply = json!({"error": "x /libs/B.svg y /libs/b.svg z /LIBS/b.svg"});
    super::replace_in_value(&mut reply, &super::Rewrite { pairs: super::hidden_text(&two), hiding: &two, fold: true });
    assert_eq!(reply["error"], "x B.svg y b.svg z b.svg", "{reply}");
    // A readable id that begins with a hidden one stays whole in any case, `loaded/` included.
    let nested = hiding(&[("loaded//libs/in", "loaded/in")], &["loaded//libs/in/a.svg"]);
    let mut reply = json!({"error": "LOADED//LIBS/IN/A.SVG"});
    super::replace_in_value(&mut reply, &super::Rewrite { pairs: super::hidden_text(&nested), hiding: &nested, fold: true });
    assert_eq!(reply["error"], "LOADED//LIBS/IN/A.SVG", "{reply}");
    let mut reply = json!({"error": "file:///C:/Libs/My%20Swatches/b.svg"});
    hide_under_a_root("escaped", &mut reply, &hidden);
    assert_eq!(reply["error"], "b.svg", "{reply}");
    let hidden = hiding(&[("loaded//libs/caf\u{e9}/b.svg", "loaded/b.svg")], &[]);
    let mut reply = json!({"error": "file:///libs/caf%C3%a9/b.svg and file:///libs%2Fcaf%c3%A9%2Fb.svg?next=%2Fdocs&x=%FF at 100%25"});
    hide_under_a_root("escaped-mixed", &mut reply, &hidden);
    assert_eq!(reply["error"], "b.svg and b.svg?next=%2Fdocs&x=%FF at 100%25", "{reply}");
    // A `file:` URL without escapes is replaced whole too, with `localhost` or another host.
    let mut reply = json!({"error": "file:///libs/caf\u{e9}/b.svg and FILE://localhost/libs/caf%C3%A9/b.svg"});
    hide_under_a_root("plain-url", &mut reply, &hidden);
    assert_eq!(reply["error"], "b.svg and b.svg", "{reply}");
    let mut reply = json!({"error": "file://remote/libs/caf\u{e9}/b.svg; file:/libs/caf\u{e9}/b.svg; file: x/libs/caf\u{e9}/b.svg"});
    hide_under_a_root("other-host", &mut reply, &hidden);
    assert_eq!(reply["error"], "b.svg; b.svg; file: xb.svg", "{reply}");
    let hidden = hiding(&[("loaded///host/share/c.svg", "loaded/c.svg")], &[]);
    let mut reply = json!({"error": "file://host/share/c.svg, file:////host/share/c.svg, file://localhost//host/share/c.svg"});
    hide_under_a_root("host-url", &mut reply, &hidden);
    assert_eq!(reply["error"], "c.svg, c.svg, c.svg", "{reply}");
}

/// Only a string with a `%XX` escape is decoded before it is searched: a `%` that begins no escape
/// leaves the text as it is, and the reply is the same either way.
#[test]
fn only_a_percent_escape_is_decoded() {
    for (text, escaped) in [("width=\"100%\"", false), ("50% off", false), ("%zz%4", false), ("%", false), ("a%2Fb", true), ("%fF", true)] {
        assert_eq!(super::has_percent_escape(text), escaped, "{text}");
        let decoded = super::decoded_with_spans(text).map(|(decoded, _)| decoded);
        assert_eq!(decoded.as_deref() != Some(text), escaped, "{text}: an escape alone changes the decoded text");
    }
    let hidden = hiding(&[("loaded//libs/b.svg", "loaded/b.svg")], &[]);
    let mut reply = json!({"error": "100% of /libs/b.svg and file:///libs%2Fb.svg"});
    super::replace_in_value(&mut reply, &super::Rewrite { pairs: super::hidden_text(&hidden), hiding: &hidden, fold: false });
    assert_eq!(reply["error"], "100% of b.svg and b.svg", "{reply}");
}

/// A path a failed request sent takes the place of a hidden library's id for the same path, written
/// with the other separator, and in another letter case when matching in any case (as on Windows).
#[test]
fn a_sent_path_replaces_a_hidden_id_for_the_same_path() {
    let mut hidden = hiding(&[(r"loaded/C:\Libs\b.svg", "loaded/b.svg (2)"), ("loaded//other/b.svg", "loaded/b.svg")], &[]);
    hidden.set_hidden(vec![("loaded/c:/libs/B.svg".to_string(), "loaded/B.svg".to_string())], true);
    let shown: Vec<&str> = hidden.hidden.iter().map(|(_, shown)| shown.as_str()).collect();
    assert_eq!(shown, ["loaded/B.svg", "loaded/b.svg"], "{hidden:?}");
    assert_eq!(hidden.sent, [("loaded/c:/libs/B.svg".to_string(), "loaded/B.svg".to_string())]);
    hidden.set_hidden(vec![("loaded//OTHER/b.svg".to_string(), "loaded/x.svg".to_string())], false);
    assert_eq!((hidden.hidden[1].1.as_str(), hidden.sent.len()), ("loaded/b.svg", 2), "{hidden:?}");
    // A library loaded by a relative path, and the absolute path it reads as, sent: the sent path's
    // file name is shown for both, not the library's numbered id.
    let mut hidden = hiding(&[("loaded/data/icon.svg", "loaded/icon.svg (2)")], &[]);
    let absolute = std::path::absolute("data/icon.svg").unwrap().to_string_lossy().into_owned();
    hidden.set_hidden(vec![(format!("loaded/{absolute}"), "loaded/icon.svg".to_string())], false);
    let mut reply = json!({"error": format!("can't read \"data/icon.svg\" or {absolute}")});
    hide_under_a_root("sent-absolute", &mut reply, &hidden);
    assert_eq!(reply["error"], "can't read \"icon.svg\" or icon.svg", "{reply}");
}

/// Outside Windows, a `\` in a native path is part of a name: a sent path that differs from a hidden
/// library's path only by `/` in place of that `\` names another file, so the library keeps its id
/// and a reply does not read either path as a spelling of the other.
#[cfg(not(windows))]
#[test]
fn a_backslash_in_a_native_path_keeps_two_paths_apart() {
    let mut hidden = hiding(&[(r"loaded//out/weird\name.svg", r"loaded/weird\name.svg")], &[]);
    hidden.set_hidden(vec![("loaded//out/weird/name.svg".to_string(), "loaded/name.svg".to_string())], false);
    assert_eq!(hidden.hidden[0].1, r"loaded/weird\name.svg", "{hidden:?}");
    let mut reply = json!({"error": r"no /out/weird\name.svg, /out/weird/name.svg or \out\weird\name.svg"});
    hide_under_a_root("native-backslash", &mut reply, &hidden);
    assert_eq!(reply["error"], r"no weird\name.svg, name.svg or \out\weird\name.svg", "{reply}");
}

/// A sent path whose text overlaps part of a hidden library's path does not keep that library's path
/// from being hidden: the hidden libraries are matched first.
#[test]
fn a_sent_path_does_not_stop_a_hidden_library_path_from_being_hidden() {
    let mut hidden = hiding(&[("loaded//home/secret/dir/lib", "loaded/lib")], &[]);
    hidden.set_hidden(vec![("loaded//dir/lib/sent-folder/longer".to_string(), "loaded/longer".to_string())], false);
    let mut reply = json!({"error": "can't read /home/secret/dir/lib/sent-folder/longer"});
    hide_under_a_root("sent-overlap", &mut reply, &hidden);
    assert_eq!(reply["error"], "can't read lib/sent-folder/longer", "{reply}");
}

/// A hidden relative path is also hidden where a reply shows it as the absolute path it reads as from
/// the working folder.
#[test]
fn a_reply_hides_a_hidden_relative_path_written_as_absolute() {
    let hidden = hiding(&[("loaded/data/icon.svg", "loaded/icon.svg")], &[]);
    let absolute = std::path::absolute("data/icon.svg").unwrap().to_string_lossy().into_owned();
    let mut reply = json!({"error": format!("can't read {absolute}")});
    hide_under_a_root("relative-absolute", &mut reply, &hidden);
    assert_eq!(reply["error"], "can't read icon.svg", "{reply}");
}

/// The paths outside the read root that a request sends, as a path, a `file:` URL (also one that names
/// another host), under `~` or starting with `../`, or as a relative path in a path param, are hidden
/// by their file names; plain text and a path inside the root are not.
#[test]
fn a_request_sends_paths_that_an_error_hides() {
    let base = crate::tests_folder::Folder::new("sent-paths");
    let root = base.join("in");
    std::fs::create_dir_all(&root).unwrap();
    let inside = root.join("a.svg").to_string_lossy().into_owned();
    let keep = json!(["a/b", inside, "file://host/g.svg"]);
    let params = json!({"path": "/x/my lib/b.svg", "file": "outside/h.svg", "list": ["file:///y/c%20d.svg", "~/e.svg", "../f.svg"], "other": keep});
    let mut sent = Vec::new();
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&root], &[]).unwrap();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || super::sent_paths(&params, &mut sent));
    let pair = |path: &str, name: &str| (format!("loaded/{path}"), format!("loaded/{name}"));
    let want = [
        pair("outside/h.svg", "h.svg"),
        pair("/y/c d.svg", "c d.svg"),
        pair("~/e.svg", "e.svg"),
        pair("../f.svg", "f.svg"),
        pair("//host/g.svg", "g.svg"),
        pair("/x/my lib/b.svg", "b.svg"),
    ];
    assert_eq!(sent, want);
}

/// Under a read root, an absolute path or a `file:` URL outside it is unreadable; an empty string, a
/// relative name and a path inside the root are not.
#[test]
fn an_absolute_path_outside_the_read_root_is_unreadable() {
    let base = crate::tests_folder::Folder::new("unreadable-absolute");
    std::fs::create_dir_all(base.join("in")).unwrap();
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&base.join("in")], &[]).unwrap();
    let inside = base.join("in").join("a.svg").to_string_lossy().into_owned();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        assert!(unreadable_absolute("/outside/root/x"));
        assert!(unreadable_absolute("file:///outside/root/x"));
        assert!(unreadable_absolute("FILE:///outside/root/x"));
        assert!(unreadable_absolute("file://other-host/share/x"));
        let url = if inside.starts_with('/') { format!("File://{inside}") } else { format!("File:///{}", inside.replace('\\', "/")) };
        assert!(!unreadable_absolute(&url), "{url}");
        assert!(super::readable_value(&url), "{url}");
        let escaped = url.replacen("/in/a.svg", "/%69n/a.svg", 1);
        assert!(!unreadable_absolute(&escaped) && super::readable_value(&escaped), "{escaped}");
        assert!(unreadable_absolute("file:///outside%2Froot/x"));
        assert!(!unreadable_absolute(""));
        assert!(!unreadable_absolute("keep"));
        assert!(!unreadable_absolute(&inside));
    });
}

/// Under a read root, an absolute path or a `file:` URL outside it is written as a path also with
/// whitespace around it, and a recorded step's text param loses it; a path inside the root stays.
#[test]
fn a_spaced_absolute_path_outside_the_read_root_is_left_out() {
    let base = crate::tests_folder::Folder::new("unreadable-spaced");
    std::fs::create_dir_all(base.join("in")).unwrap();
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&base.join("in")], &[]).unwrap();
    let inside = format!(" {} ", base.join("in").join("a.svg").to_string_lossy());
    let mut params = json!({"target": " /outside/root/x", "name": "\tfile:///outside/root/x ", "keep": inside, "list": [" /outside/root/y"]});
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        assert!(super::unreadable_path_like(" /outside/root/x"));
        assert!(super::unreadable_path_like("\tfile:///outside/root/x "));
        assert!(!super::unreadable_path_like(&inside), "{inside}");
        leave_out_unreadable_params(params.as_object_mut().unwrap(), vectorcraft_engine::cmd::ParamsPlace::top(None));
    });
    assert_eq!(params, json!({"keep": inside, "list": []}));
}

/// Under a read root, an empty or blank value names no path, so a recorded step keeps it under a path
/// param and in a path param's list, a folder preference reset in a `prefs.set` step's `values`
/// included; a path outside the root is still left out.
#[test]
fn an_empty_path_param_stays_under_a_read_root() {
    let base = crate::tests_folder::Folder::new("unreadable-empty");
    std::fs::create_dir_all(base.join("in")).unwrap();
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&base.join("in")], &[]).unwrap();
    let mut params = json!({
        "values": {"fontsFolder": "", "templatesFolder": " ", "recoveryFolder": "/outside/root/x"},
        "path": "", "destinationFolder": " ", "files": ["", "/outside/root/y"],
    });
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        super::leave_out_unreadable_step("prefs.set", params.as_object_mut().unwrap());
    });
    assert_eq!(params, json!({"values": {"fontsFolder": "", "templatesFolder": " "}, "path": "", "destinationFolder": " ", "files": [""]}));
}

/// Without a read root, a `file:` URL that names another host may be read, and a recorded step keeps
/// it.
#[test]
fn a_url_naming_another_host_stays_without_a_read_root() {
    assert!(!unreadable_absolute("file://host/share/a.svg"));
    assert!(super::readable_value("file://host/share/a.svg"));
    let mut params = json!({"path": "file://host/share/a.svg", "list": ["file://host/share/b.svg"]});
    let fields = params.as_object_mut().unwrap();
    leave_out_unreadable_params(fields, vectorcraft_engine::cmd::ParamsPlace::top(None));
    assert_eq!(params, json!({"path": "file://host/share/a.svg", "list": ["file://host/share/b.svg"]}));
}

/// Under a read root, a recorded step loses a relative path outside it under a key that names a file
/// or a folder as its command reads it (also inside a `command.batch` step), and a `file:` URL outside
/// it under any key. A web link, a choice or a switch whose name ends like a path key's, and a key
/// that names part of the document in its command, keep their values; the same key in a command that
/// doesn't take it as a param names a file.
#[test]
fn recorded_steps_filter_only_unreadable_locations() {
    use vectorcraft_engine::cmd::ParamsPlace;
    let root = std::env::temp_dir().join(format!("vc-recorded-locations-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&root], &[]).unwrap();
    let steps = [
        ("document.compare", json!({"diffPath": "elsewhere/a.svg", "directory": "elsewhere", "keep": 1})),
        ("attributes.set", json!({"url": "https://example.com/elsewhere/a.html", "note": "kept"})),
        ("object.slice.options", json!({"url": "file:///elsewhere/a.html"})),
        ("object.path.simplify", json!({"wholePaths": "elsewhere/a", "alignToPath": "elsewhere/b", "linksFolder": "elsewhere/c"})),
        ("document.exportPresets.save", json!({"settings": {"folders": "item/format", "formats": [{"folder": "elsewhere/png"}]}})),
        ("text.createInPath", json!({"path": "elsewhere/shape"})),
        ("object.setLiveShape", json!({"path": "elsewhere/shape"})),
        ("command.batch", json!({"commands": [{"command": "document.save", "params": {"path": "elsewhere/b.svg"}}]})),
    ];
    let filtered: Vec<Value> = vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        steps
            .iter()
            .map(|(id, params)| {
                let mut params = params.clone();
                leave_out_unreadable_params(params.as_object_mut().unwrap(), ParamsPlace::of(id));
                params
            })
            .collect()
    });
    let _ = std::fs::remove_dir_all(root);
    let want = [
        json!({"keep": 1}),
        json!({"url": "https://example.com/elsewhere/a.html", "note": "kept"}),
        json!({}),
        json!({"wholePaths": "elsewhere/a", "alignToPath": "elsewhere/b", "linksFolder": "elsewhere/c"}),
        json!({"settings": {"folders": "item/format", "formats": [{}]}}),
        json!({"path": "elsewhere/shape"}),
        json!({}),
        json!({"commands": [{"command": "document.save", "params": {}}]}),
    ];
    assert_eq!(filtered, want);
}

/// Under a read root, a recorded step loses the relative paths outside it that `dxf.xrefPaths` gives by
/// the names of the external references, also inside a `command.batch` step, and keeps those inside it.
#[test]
fn recorded_steps_leave_out_unreadable_xref_paths() {
    let base = crate::tests_folder::Folder::new("recorded-xrefs");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*base], &[]).unwrap();
    let inside = base.join("rooms.dxf").to_string_lossy().into_owned();
    let dxf = json!({"fit": true, "xrefPaths": {"Plan": "private/plan.dxf", "folder": "private/folder.dxf", "Rooms": inside}});
    let mut place = json!({"path": inside, "dxf": dxf});
    let mut batch = json!({"commands": [{"command": "document.open", "params": place}]});
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        super::leave_out_unreadable_step("file.place", place.as_object_mut().unwrap());
        super::leave_out_unreadable_step("command.batch", batch.as_object_mut().unwrap());
    });
    let want = json!({"path": inside, "dxf": {"fit": true, "xrefPaths": {"Rooms": inside}}});
    assert_eq!(place, want);
    assert_eq!(batch, json!({"commands": [{"command": "document.open", "params": want}]}));
}

/// Under a read root, a recorded step's dialog field loses a `value` outside it when its `field` names a
/// path param, alone or in a `fields` list, and keeps one inside it, a web link in a `file` field and the
/// value of any other field.
#[test]
fn recorded_steps_read_a_dialog_fields_value_as_the_field_it_sets() {
    let base = crate::tests_folder::Folder::new("recorded-dialog");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*base], &[]).unwrap();
    let inside = base.join("rooms.dxf").to_string_lossy().into_owned();
    let mut one = json!({"field": "path", "value": "private/plan.dxf"});
    let mut list = json!({"fields": [
        {"field": "xrefPaths", "value": {"Plan": "private/plan.dxf", "Rooms": inside}},
        {"field": "paths", "value": ["private/plan.dxf", inside]},
        {"field": "path", "value": inside},
        {"field": "path", "value": "https://plans/e.dxf"},
        {"field": "file", "value": "https://example.com/lib/b.js"},
        {"field": "layout", "value": "a/b"},
    ]});
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        super::leave_out_unreadable_step("ui.dialog.set", one.as_object_mut().unwrap());
        super::leave_out_unreadable_step("ui.dialog.set", list.as_object_mut().unwrap());
    });
    assert_eq!(one, json!({"field": "path"}));
    let want = json!({"fields": [
        {"field": "xrefPaths", "value": {"Rooms": inside}},
        {"field": "paths", "value": [inside]},
        {"field": "path", "value": inside},
        {"field": "path"},
        {"field": "file", "value": "https://example.com/lib/b.js"},
        {"field": "layout", "value": "a/b"},
    ]});
    assert_eq!(list, want);
}

/// The dialog fields that hold a path under a name no command takes as a param, and the scratch disk
/// preferences, are read as paths in a reply and in a recorded step; a scratch disk choice is not one.
#[test]
fn a_dialog_field_that_is_no_commands_param_holds_a_path() {
    let base = crate::tests_folder::Folder::new("dialog-own-paths");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*base], &[]).unwrap();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        for field in ["chosen", "picks"] {
            let mut step = json!({"field": field, "value": ["private/job", null]});
            let mut sent = Vec::new();
            super::sent_paths(&step, &mut sent);
            assert_eq!(sent, [("loaded/private/job".to_string(), "loaded/job".to_string())], "{field}");
            super::leave_out_unreadable_step("ui.dialog.set", step.as_object_mut().unwrap());
            assert_eq!(step, json!({"field": field, "value": [null]}));
        }
        for field in ["devicePath", "ppd.path", "searchFolder", "texturePath", "scratchPrimary", "scratchSecondary"] {
            let mut step = json!({"field": field, "value": "private/job"});
            let mut sent = Vec::new();
            super::sent_paths(&step, &mut sent);
            assert_eq!(sent, [("loaded/private/job".to_string(), "loaded/job".to_string())], "{field}");
            super::leave_out_unreadable_step("ui.dialog.set", step.as_object_mut().unwrap());
            assert_eq!(step, json!({"field": field}));
        }
        let mut choice = json!({"field": "scratchPrimary", "value": "Startup"});
        super::leave_out_unreadable_step("ui.dialog.set", choice.as_object_mut().unwrap());
        assert_eq!(choice, json!({"field": "scratchPrimary", "value": "Startup"}));
    });
}

/// A folder that `prefs.set` sets, as its `value` or among its `values`, is a path that the request sends, also in a step
/// of a batch, and a recorded step leaves it out. A scratch disk choice and the value of another preference are not.
#[test]
fn a_folder_that_prefs_set_sets_is_a_sent_path() {
    let base = crate::tests_folder::Folder::new("prefs-set-paths");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*base], &[]).unwrap();
    let set = |params: Value| json!({"command": "prefs.set", "params": params});
    let single = json!({"key": "scratchPrimary", "value": "private/job"});
    let several = json!({"values": {"scratchPrimary": "Startup", "scratchSecondary": "private/job"}});
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        let batch = json!({"command": "command.batch", "params": {"commands": [set(single.clone())]}});
        for request in [set(single.clone()), set(several.clone()), batch] {
            let mut sent = Vec::new();
            super::sent_paths(&request, &mut sent);
            assert_eq!(sent, [("loaded/private/job".to_string(), "loaded/job".to_string())], "{request}");
        }
        let mut sent = Vec::new();
        super::sent_paths(&set(json!({"key": "scratchPrimary", "value": "Startup"})), &mut sent);
        super::sent_paths(&set(json!({"key": "units", "value": "private/job"})), &mut sent);
        assert_eq!(sent, []);
        for (mut step, kept) in [(single, json!({"key": "scratchPrimary"})), (several, json!({"values": {"scratchPrimary": "Startup"}}))] {
            super::leave_out_unreadable_step("prefs.set", step.as_object_mut().unwrap());
            assert_eq!(step, kept);
        }
    });
}

/// The reply to a `prefs.set` that is refused names the folder it sends by its last part, whether the request gives the
/// preference as its `key` or among its `values`.
#[test]
fn a_refused_folder_preference_is_named_by_its_last_part() {
    let base = crate::tests_folder::Folder::new("prefs-set-refused");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*base], &[&*base]).unwrap();
    for params in [json!({"key": "recoveryFolder", "value": "elsewhere/job"}), json!({"values": {"recoveryFolder": "elsewhere/job"}})] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        let request = json!({"command": "prefs.set", "params": params});
        let reply = vectorcraft_engine::file_access::confine(roots.as_ref(), || crate::testing::control_reply(&mut app, "engine.execute", request));
        let error = reply["error"].as_str().unwrap_or_default();
        assert!(error.contains("outside the write root") && error.ends_with(": job"), "{reply}");
    }
}

/// A command may name a path it was given with spaces around it without them, and the reply hides that path too. On
/// Windows it also hides the folders of a path separated by colons, which is one file name on other systems.
#[test]
fn an_error_hides_the_folders_of_a_sent_path_however_it_is_written() {
    let base = crate::tests_folder::Folder::new("sent-forms");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*base], &[]).unwrap();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let colons = "Disk:Folder:menu.js";
    for (file, shown) in [(" private/menu.js ", "menu.js"), (colons, if cfg!(windows) { "menu.js" } else { colons })] {
        let request = json!({"command": "svgInteractivity.removeFile", "params": {"file": file}});
        let reply = vectorcraft_engine::file_access::confine(roots.as_ref(), || crate::testing::control_reply(&mut app, "engine.execute", request));
        let error = reply["error"].as_str().unwrap_or_default();
        assert!(error.contains(&format!("\"{shown}\" isn't linked")), "{reply}");
    }
}

/// A reply without a `/`, a `\` or a `%` is searched for a colon-separated path the request sends on Windows or that
/// is written for another platform.
#[test]
fn a_reply_is_searched_for_a_path_separated_by_colons_on_windows() {
    let reply = json!({"error": "\"Disk:Folder:menu.js\" isn't linked"});
    let sent = json!({"command": "svgInteractivity.removeFile", "params": {"file": "Disk:Folder:menu.js"}});
    assert!(super::may_hold_a_path(&reply, &sent, true));
    assert!(!super::may_hold_a_path(&reply, &sent, false));
    assert!(!super::may_hold_a_path(&reply, &json!({"params": {"file": "menu.js"}}), true));
    #[cfg(not(windows))]
    {
        let base = crate::tests_folder::Folder::new("sent-foreign-drive-relative");
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*base], &[]).unwrap();
        let mut reply = json!({"error": "\"D:Work:menu.js\" isn't linked"});
        let sent = json!({"command": "svgInteractivity.removeFile", "params": {"file": " D:Work:menu.js "}});
        vectorcraft_engine::file_access::confine(roots.as_ref(), || super::Hiding::default().hide(&mut reply, &sent));
        assert_eq!(reply["error"], "\"menu.js\" isn't linked");
    }
}

/// JavaScript Files replies name unreadable selected files by their file names and show whole web links.
#[test]
fn a_file_selected_in_javascript_files_is_a_sent_path() {
    let base = crate::tests_folder::Folder::new("sent-selected");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*base], &[]).unwrap();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let file = "private/menu.js";
    let link = "https://example.com/menu.js";
    for linked in [file, link] {
        app.run("svgInteractivity.addFile", json!({"file": linked})).unwrap();
    }
    let set = |app: &mut VectorcraftApp, params| {
        vectorcraft_engine::file_access::confine(roots.as_ref(), || crate::testing::control_reply(app, "ui.dialog.set", params))
    };
    crate::dialogs::javascript_files::open(&mut app).unwrap();
    let reply = set(&mut app, json!({"fields": [{"field": "selected", "value": file}]}));
    assert_eq!(reply["result"]["fields"]["selected"], "menu.js", "{reply}");
    let reply = set(&mut app, json!({"fields": [{"field": "selected", "value": link}]}));
    assert_eq!(reply["result"]["fields"]["selected"], link, "{reply}");

    // The unknown field echoes the selected value in an error. The dialog snapshot's redaction does not apply here.
    for (selected, shown) in [(file, "menu.js"), (link, link)] {
        let reply = set(&mut app, json!({"fields": [{"field": "selected", "value": selected}, {"field": selected, "value": ""}]}));
        let error = reply["error"].as_str().unwrap();
        assert!(error.contains(&format!("no field `{shown}`")), "{reply}");
    }

    let reply = set(&mut app, json!({"fields": [{"field": "selected", "value": file}], "action": "cancel"}));
    assert_eq!(reply["result"]["dialog"]["fields"]["selected"], "menu.js", "{reply}");
    assert!(!app.dialogs().unwrap().with(|host| host.is_open::<crate::dialogs::javascript_files::JavaScriptFiles>()));

    crate::dialogs::javascript_files::open(&mut app).unwrap();
    crate::dialogs::confirm::ask(&mut app, "Really?", "", "edit.undo", json!({}));
    let params = json!({"fields": [{"field": "selected", "value": file}]});
    let reply = set(&mut app, params.clone());
    assert!(reply["error"].is_string(), "{reply}");
    // The top dialog refuses the field without echoing its value.
    let hiding = super::Hiding { field_names: super::field_names(&app, &params), ..Default::default() };
    let mut reply = json!({"error": format!("no file {file} here")});
    vectorcraft_engine::file_access::confine(roots.as_ref(), || hiding.hide(&mut reply, &params));
    assert_eq!(reply["error"], "no file private/menu.js here", "another dialog is on top");
}

/// Under a read root, a recorded step keeps a web link in the `file` param of a command that takes links,
/// also inside a `command.batch` step, and loses a path (a colon-separated one on Windows too) or a `file:`
/// URL there and a URL in a param that takes only files.
#[test]
fn recorded_steps_keep_a_web_link_where_links_are_taken() {
    let base = crate::tests_folder::Folder::new("recorded-links");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*base], &[]).unwrap();
    let link = json!({"file": "https://example.com/lib/b.js"});
    let steps = [
        ("svgInteractivity.addFile", link.clone(), link.clone()),
        ("svgInteractivity.removeFile", link.clone(), link.clone()),
        ("svgInteractivity.addFile", json!({"file": "private/g.js"}), json!({})),
        ("svgInteractivity.addFile", json!({"file": "file:///outside/root/a.js"}), json!({})),
        ("svgInteractivity.addFile", json!({"file": "Studio:Clients:menu.js"}), json!({})),
        ("svgInteractivity.addFile", json!({"file": "Studio:Clients/menu.js"}), json!({})),
        // A listed scheme needs no `//`; an unlisted name before a colon may be a disk's.
        ("svgInteractivity.addFile", json!({"file": "data:text/javascript,go()"}), json!({"file": "data:text/javascript,go()"})),
        ("svgInteractivity.addFile", json!({"file": "acme:menu.js"}), json!({})),
        ("document.open", json!({"path": "private://plans/f.dxf"}), json!({})),
    ];
    let batch = |params: fn(&(&str, Value, Value)) -> Value| {
        let commands: Vec<Value> = steps.iter().map(|step| json!({"command": step.0, "params": params(step)})).collect();
        json!({"commands": commands})
    };
    let mut batched = batch(|step| step.1.clone());
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        for (command, params, want) in &steps {
            let mut params = params.clone();
            super::leave_out_unreadable_step(command, params.as_object_mut().unwrap());
            assert_eq!(params, *want, "{command}");
        }
        super::leave_out_unreadable_step("command.batch", batched.as_object_mut().unwrap());
    });
    assert_eq!(batched, batch(|step| step.2.clone()));
}

/// Inside `xrefPaths`, `field` and `value` are names of external references, not a dialog field: a URL-like
/// path under `value` is hidden in a reply and left out of a recorded step, as the other references' are.
/// In a data set's `values` they are names of variables, whose text stays.
#[test]
fn members_named_field_and_value_are_not_a_dialog_field() {
    let base = crate::tests_folder::Folder::new("named-field-value");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*base], &[]).unwrap();
    let mut params = json!({"dxf": {"xrefPaths": {"field": "file", "value": "https://plans/f.dxf"}}});
    let sent_params = json!({"command": "document.open", "params": params});
    let variables = json!({"values": {"field": "searchFolder", "value": "Summer/Sale"}});
    let mut data_set = variables.clone();
    let mut sent = Vec::new();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        super::sent_paths(&json!({"command": "dataset.set", "params": data_set}), &mut sent);
        assert_eq!(sent, []);
        super::leave_out_unreadable_step("dataset.set", data_set.as_object_mut().unwrap());
        super::sent_paths(&sent_params, &mut sent);
        super::leave_out_unreadable_step("document.open", params.as_object_mut().unwrap());
    });
    assert_eq!(data_set, variables);
    assert_eq!(sent, [("loaded/https://plans/f.dxf".to_string(), "loaded/f.dxf".to_string())]);
    assert_eq!(params, json!({"dxf": {"xrefPaths": {}}}));
}

/// A relative path outside the read root that a request gives in `dxf.xrefPaths` is hidden in its
/// reply as one under `path` is.
#[test]
fn a_reply_hides_the_xref_paths_the_request_sent() {
    let sent = json!({"command": "document.open", "params": {"dxf": {"xrefPaths": {"Plan": "private/plan.dxf"}}}});
    let mut reply = json!({"error": "can't read private/plan.dxf"});
    let base = crate::tests_folder::Folder::new("sent-xrefs");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*base], &[]).unwrap();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || super::Hiding::default().hide(&mut reply, &sent));
    assert_eq!(reply["error"], "can't read plan.dxf");
}

/// The `value` a request gives a dialog's path field counts as that field's param, alone or in a
/// `fields` list: its relative paths outside the read root are hidden, also as the absolute paths the
/// dialog keeps. The value of another field is not a path.
#[test]
fn a_dialog_fields_value_is_read_as_the_field_it_sets() {
    let base = crate::tests_folder::Folder::new("dialog-xrefs");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[base.as_path()], &[]).unwrap();
    let one = json!({"field": "xrefPaths", "value": {"Plan": "private/plan.dxf"}});
    let list = json!({"fields": [{"field": "layout", "value": "a/b"}, {"field": "file", "value": "private/log.txt"}]});
    let kept = std::path::absolute("private/plan.dxf").unwrap().to_string_lossy().into_owned();
    let mut reply = json!({"result": {"dialog": {"fields": {"xrefPaths": {"Plan": kept}}}}});
    let mut sent = Vec::new();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        super::sent_paths(&list, &mut sent);
        super::Hiding::default().hide(&mut reply, &one);
    });
    assert_eq!(sent, [("loaded/private/log.txt".to_string(), "loaded/log.txt".to_string())]);
    assert_eq!(reply["result"]["dialog"]["fields"]["xrefPaths"], json!({"Plan": "plan.dxf"}));
}

/// A plug-in's text param named as a path field of the app's own dialogs is text in a reply, in the plug-in
/// effect's dialog and in a filter's own dialog. The Glass effect's `texturePath` is a path, and so is a
/// plug-in's `path`.
#[test]
fn a_plug_ins_param_named_as_a_dialogs_path_field_is_text_in_a_reply() {
    use vectorcraft_plugins::wat as tpl;
    let base = crate::tests_folder::Folder::new("plug-in-fields");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[base.as_path()], &[]).unwrap();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    let text = r#"{"type":"string","default":"","label":"Text"}"#;
    let params = format!(r#"{{"texturePath":{text},"searchFolder":{text},"path":{text}}}"#);
    for (id, kind) in [("test.ui.replyeffect", "effect"), ("test.ui.replyfilter", "filter")] {
        let wasm = wat::parse_str(tpl::module(&tpl::manifest(id, kind, &params), tpl::ECHO, "", 1)).unwrap();
        app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
    }
    let mut shown = |command: &str, params: Value, fields: &[&str]| {
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        app.run(command, params).unwrap();
        let sets: Vec<Value> = fields.iter().map(|field| json!({"field": field, "value": format!("private/{field}")})).collect();
        let request = json!({"fields": sets, "action": "cancel"});
        let ctx = app.ui_ctx.clone().expect("a window");
        let (request, _) = ControlRequest::new("ui.dialog.set", request);
        let reply = vectorcraft_engine::file_access::confine(roots.as_ref(), || handle(&mut app, &ctx, &request));
        let Reply::Done(reply) = reply else { panic!("expected immediate reply") };
        crate::dialogs::host::pump(&mut app, &ctx);
        let set = &reply["result"]["dialog"]["fields"];
        fields.iter().map(|field| set[*field].as_str().unwrap_or_else(|| panic!("{field}: {reply}")).to_owned()).collect::<Vec<_>>()
    };
    let all = ["texturePath", "searchFolder", "path"];
    let effect = shown("effect.dialog", json!({"effect": "plugin.test.ui.replyeffect", "item": null}), &all);
    let filter = shown("plugin.dialog", json!({"id": "test.ui.replyfilter"}), &all);
    let glass = shown("effect.dialog", json!({"effect": "distort.glass", "item": null}), &["texturePath"]);
    for id in ["test.ui.replyeffect", "test.ui.replyfilter"] {
        app.run("plugin.remove", json!({"id": id})).unwrap();
    }
    assert_eq!(effect, ["private/texturePath", "private/searchFolder", "path"]);
    assert_eq!(filter, ["private/texturePath", "private/searchFolder", "path"]);
    assert_eq!(glass, ["texturePath"]);
    // A path sent as a field's name is still hidden, since a refusal may repeat it.
    let outside = std::path::absolute("private/secret.svg").unwrap().to_string_lossy().into_owned();
    let sent = super::without_own_fields(&json!({"fields": [{"field": outside, "value": 1}]}));
    let mut paths = Vec::new();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || super::sent_paths(&sent, &mut paths));
    assert_eq!(paths, [(format!("loaded/{outside}"), "loaded/secret.svg".to_string())]);
}

/// A URL of any scheme but `file:` in a dialog's `file` field or in the `file` param of a command that
/// takes links is not a path, so a reply shows it whole. A path or a `file:` URL there, and a URL in a
/// param that takes only files, is a path.
#[test]
fn a_web_link_where_links_are_taken_is_not_a_sent_path() {
    let base = crate::tests_folder::Folder::new("sent-links");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[base.as_path()], &[]).unwrap();
    let mut sent = Vec::new();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        super::sent_paths(&json!({"field": "file", "value": "https://example.com/lib/b.js"}), &mut sent);
        super::sent_paths(&json!({"field": "file", "value": "HTTP://example.com/lib/d.js"}), &mut sent);
        super::sent_paths(&json!({"command": "svgInteractivity.addFile", "params": {"file": "https://example.com/lib/b.js"}}), &mut sent);
        super::sent_paths(&json!({"command": "svgInteractivity.removeFile", "params": {"file": " ftp://example.com/lib/b.js"}}), &mut sent);
        assert_eq!(sent, []);
        super::sent_paths(&json!({"command": "svgInteractivity.addFile", "params": {"file": "private/g.js"}}), &mut sent);
        super::sent_paths(&json!({"field": "file", "value": "FILE:///outside/root/a.js"}), &mut sent);
        super::sent_paths(&json!({"field": "path", "value": "https://plans/e.dxf"}), &mut sent);
        super::sent_paths(&json!({"command": "document.open", "params": {"path": "private://plans/f.dxf"}}), &mut sent);
    });
    let names: Vec<&str> = sent.iter().map(|(_, shown)| shown.as_str()).collect();
    assert_eq!(names, ["loaded/g.js", "loaded/a.js", "loaded/e.dxf", "loaded/f.dxf"], "{sent:?}");
}

/// A request only reads the files `dxf.xrefPaths` gives, and a dialog field may name a file that is only
/// read, so neither counts as a file the request wrote inside the write roots; a command's `path` does.
#[test]
fn xref_paths_and_dialog_values_are_not_written_paths() {
    let base = crate::tests_folder::Folder::new("written-xrefs");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[], &[&*base]).unwrap();
    let xref = base.join("plan.dxf").to_string_lossy().into_owned();
    let out = base.join("out.svg").to_string_lossy().into_owned();
    let sent = json!({"commands": [
        {"command": "document.open", "params": {"dxf": {"xrefPaths": {"Plan": xref}}}},
        {"field": "xrefPaths", "value": {"path": xref}},
        {"field": "path", "value": xref},
        {"command": "document.save", "params": {"path": out}},
    ]});
    let mut given = Vec::new();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        super::written_paths(&sent, vectorcraft_engine::cmd::ParamsPlace::top(None), false, &mut given);
    });
    assert_eq!(given, [out]);
}

/// A request's relative path outside the read root is hidden in a reply where the command it calls
/// reads it as a file, and a web link or a key that names part of the document there is not.
#[test]
fn a_request_sends_paths_as_its_command_reads_them() {
    let root = std::env::temp_dir().join(format!("vc-sent-command-paths-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&root], &[]).unwrap();
    let mut sent = Vec::new();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        super::sent_paths(&json!({"command": "attributes.set", "params": {"url": "https://example.com/a/page.html"}}), &mut sent);
        super::sent_paths(&json!({"command": "object.path.simplify", "params": {"wholePaths": "out/w.svg"}}), &mut sent);
        super::sent_paths(&json!({"command": "document.compare", "params": {"diffPath": "out/d.svg"}}), &mut sent);
        super::sent_paths(&json!({"command": "file.place", "params": {"directory": "out/folder"}}), &mut sent);
    });
    let _ = std::fs::remove_dir_all(root);
    let pair = |path: &str, name: &str| (format!("loaded/{path}"), format!("loaded/{name}"));
    assert_eq!(sent, [pair("out/d.svg", "d.svg"), pair("out/folder", "folder")]);
}

/// A hidden path quoted with `{:?}` is hidden with its quotes and control characters escaped.
#[test]
fn a_reply_hides_a_quoted_path_with_escaped_quotes() {
    let hidden = hiding(&[("loaded//outside/a\"b\t.svg", "loaded/a\"b\t.svg")], &[]);
    let mut reply = json!({"error": format!("can't read {:?}", "/outside/a\"b\t.svg")});
    hide_under_a_root("quoted", &mut reply, &hidden);
    assert_eq!(reply["error"], "can't read \"a\\\"b\\t.svg\"", "{reply}");
}

/// Each replacement is chosen from the text as given: a hidden path inside the id shown for another
/// hidden library is not replaced again, and a readable id written with `%XX` escapes keeps the hidden
/// path it begins with.
#[test]
fn a_reply_replaces_each_hidden_text_once() {
    let hidden = hiding(&[("loaded//b.svg", "loaded/b.svg")], &[]);
    let mut reply = json!({"error": "no loaded//b.svg"});
    hide_under_a_root("root-file", &mut reply, &hidden);
    assert_eq!(reply["error"], "no loaded/b.svg", "{reply}");
    let hidden = hiding(&[("loaded//art/in", "loaded/in")], &["loaded//art/in work/a.svg"]);
    let mut reply = json!({"error": "file:///art/in%20work/a.svg"});
    hide_under_a_root("escaped-readable", &mut reply, &hidden);
    assert_eq!(reply["error"], "file:///art/in%20work/a.svg", "{reply}");
    // A URL whose scheme another hidden path took already is cut at its path.
    let hidden = hiding(&[("loaded//a", "loaded/a"), ("loaded/file", "loaded/file")], &[]);
    let mut reply = json!({"error": "file:///a"});
    hide_under_a_root("scheme-taken", &mut reply, &hidden);
    assert_eq!(reply["error"], "file://a", "{reply}");
    // Keys that come to read the same keep every field; a key that is not rewritten keeps its name.
    let hidden = hiding(&[("loaded//out/a.svg", "loaded/a.svg")], &[]);
    let mut reply = json!({"result": {"a.svg": 1, "file:///out/a.svg": 2, "/out/a.svg": 3}});
    hide_under_a_root("same-keys", &mut reply, &hidden);
    assert_eq!(reply["result"]["a.svg"], 1, "{reply}");
    let mut values: Vec<_> = reply["result"].as_object().map(|o| o.values().filter_map(Value::as_u64).collect()).unwrap_or_default();
    values.sort_unstable();
    assert_eq!(values, [1, 2, 3], "{reply}");
}

/// A library saved with another platform's absolute path is hidden, also when the working folder is
/// inside the read root.
#[test]
fn a_library_saved_with_another_platforms_path_is_hidden() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.ui.color_guide_limit = r"loaded/C:\Users\someone\b.svg".to_string();
    let here = std::env::current_dir().unwrap();
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&here], &[]).unwrap();
    let hiding = vectorcraft_engine::file_access::confine(roots.as_ref(), || super::unreadable_library_ids(&app));
    assert_eq!(hiding.hidden, [(r"loaded/C:\Users\someone\b.svg".to_string(), "loaded/b.svg".to_string())], "{hiding:?}");
}

/// Another platform's absolute path is outside the read root, also when the working folder is inside
/// it: a request that sends one sees it by its file name.
#[test]
fn another_platforms_absolute_path_is_unreadable() {
    let here = std::env::current_dir().unwrap();
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&here], &[]).unwrap();
    let path = r"C:\Users\someone\private.svg";
    let mut sent = Vec::new();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        assert!(!super::readable(path) && unreadable_absolute(path));
        super::sent_paths(&json!({"list": [path]}), &mut sent);
    });
    assert_eq!(sent, [(format!("loaded/{path}"), "loaded/private.svg".to_string())]);
}

/// A hidden relative path is hidden where it stands alone or after leading `./` and `../` parts, and
/// stays where it ends a longer path, also one with a `.` or `..` part before it.
#[test]
fn a_reply_keeps_a_longer_path_that_ends_with_a_hidden_relative_path() {
    let hidden = hiding(&[("loaded/data/icon.svg", "loaded/icon.svg")], &[]);
    let mut reply = json!({"result": "kept /work/data/icon.svg and xdata/icon.svg, hid ./data/icon.svg, \"data/icon.svg\" and loaded/data/icon.svg"});
    hide_under_a_root("relative", &mut reply, &hidden);
    assert_eq!(reply["result"], "kept /work/data/icon.svg and xdata/icon.svg, hid ./icon.svg, \"icon.svg\" and loaded/icon.svg", "{reply}");
    let mut reply = json!({"result": "kept /allowed/./data/icon.svg, /allowed/../data/icon.svg and a./data/icon.svg, hid ../data/icon.svg and './../data/icon.svg'"});
    hide_under_a_root("relative-dots", &mut reply, &hidden);
    assert_eq!(
        reply["result"], "kept /allowed/./data/icon.svg, /allowed/../data/icon.svg and a./data/icon.svg, hid ../icon.svg and './../icon.svg'",
        "{reply}"
    );
}

/// Outside Windows a `\` is part of a file name: a sent path outside the read root is shown by its
/// whole file name.
#[cfg(not(windows))]
#[test]
fn a_sent_path_keeps_a_backslash_in_its_file_name() {
    let root = crate::tests_folder::Folder::new("sent-backslash");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
    let mut sent = Vec::new();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || super::sent_paths(&json!({"path": "/out/weird\\name.svg"}), &mut sent));
    assert_eq!(sent, [("loaded//out/weird\\name.svg".to_string(), "loaded/weird\\name.svg".to_string())]);
}

/// A path outside the read root that a request sent is shown by its file name in a reply that succeeded
/// as in one that failed.
#[test]
fn a_sent_path_reads_the_same_whatever_the_outcome() {
    let app = VectorcraftApp::new(Session::new(), Services::default());
    let root = crate::tests_folder::Folder::new("sent-outcome");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
    let sent = json!({"path": "/outside/b.svg"});
    let mut done = json!({"ok": true, "result": {"path": "/outside/b.svg"}});
    let mut failed = json!({"ok": false, "error": "can't read /outside/b.svg"});
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        super::hide_in_reply(&app, &mut done, &sent, super::Hiding::default());
        super::hide_in_reply(&app, &mut failed, &sent, super::Hiding::default());
    });
    assert_eq!(done["result"]["path"], "b.svg", "{done}");
    assert_eq!(failed["error"], "can't read b.svg", "{failed}");
}

#[test]
fn deferred_pointer_reply_uses_the_gesture_document_after_file_new() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let gesture = app.session.active().map(|d| d.uid);

    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("tool.select", json!({"tool": "rectangle"})).unwrap();

    let result = super::pointer_reply_for(&app, gesture);
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["result"]["selection"], json!([id]));
    assert_eq!(result["result"]["key"], Value::Null);
    assert_eq!(result["result"]["tool"], "rectangle");
}

/// Params that are no object are refused, so a request that names its dialog in a list answers no other one.
#[test]
fn dialog_requests_refuse_params_that_are_no_object() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx));
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": "#808080"})).unwrap();
    crate::dialogs::color_balance::open(&mut app);
    for method in ["ui.dialog.set", "ui.dialog.confirm", "ui.dialog.cancel"] {
        for params in [json!([]), json!(["top"]), json!("top"), json!(1)] {
            let (req, reply) = ControlRequest::new(method, params.clone());
            tx.send(req).unwrap();
            crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
            let refused = reply.try_recv().ok().map(|reply| (reply["ok"].clone(), reply["error"].is_string()));
            assert_eq!(refused, Some((json!(false), true)), "{method} {params}");
            assert!(app.any_dialog_open(), "{method} {params} leaves the dialog open");
        }
    }
}

/// A confirm of a dialog that holds its OK replies with the app's answer, through both ways of confirming:
/// `ui.dialog.confirm` gets the refusal of a color adjustment confirmed in another document than the one it
/// opened in, and `ui.dialog.set {action: "confirm"}` in its own document gets the acceptance. While the
/// window is hidden, the request asks for the pass that pumps the dialogs, and the reply waits for it.
#[test]
fn a_held_confirm_replies_with_the_apps_answer() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx));
    let ctx = app.ui_ctx.clone().unwrap();
    let mut ids = Vec::new();
    for _ in 0..2 {
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        ids.push(app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
        app.run("paint.setFill", json!({"color": "#808080"})).unwrap();
    }
    let fill = |app: &VectorcraftApp, id: u64| {
        let node = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
        node.appearance.fill_paint().color().unwrap().to_hex()
    };
    app.run("document.activate", json!({"index": 0})).unwrap();
    crate::dialogs::color_balance::open(&mut app);
    app.dialogs()
        .unwrap()
        .with(|h| h.set_json_field(&ctx, craft::ui::dialog::dialog_id(crate::dialogs::color_balance::KIND), "r", json!(20)))
        .unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();

    let (req, reply) = ControlRequest::new("ui.dialog.confirm", json!({}));
    tx.send(req).unwrap();
    crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
    let refused = json!({"ok": false, "error": "This adjustment can only apply to the document where it was opened."});
    assert_eq!(reply.try_recv().ok(), Some(refused), "the confirm replies with the app's refusal");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "the other document is not adjusted");
    assert_eq!(fill(&app, ids[1]), "#808080");

    app.run("document.activate", json!({"index": 0})).unwrap();
    let hidden = || {
        let mut raw = egui::RawInput::default();
        raw.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { minimized: Some(true), ..Default::default() });
        raw
    };
    let (req, reply) = ControlRequest::new("ui.dialog.set", json!({"fields": [], "action": "confirm"}));
    tx.send(req).unwrap();
    // A hidden window runs only the app's logic until it is asked to paint.
    let out = crate::testing::part_frame(&mut app, &ctx, hidden(), |app, ui| app.tick(ui.ctx()));
    assert!(reply.try_recv().is_err(), "the reply waits for the app's answer");
    let commands = out.viewport_output.get(&egui::ViewportId::ROOT).map_or(&[][..], |v| v.commands.as_slice());
    assert!(commands.contains(&egui::ViewportCommand::RequestPaintWhileHidden), "the held OK asks for a pass: {commands:?}");
    crate::testing::app_frame(&mut app, &ctx, hidden());
    let r = reply.try_recv().expect("the confirm replies once the app accepts it");
    assert_eq!(r["ok"], true, "{r}");
    // A set with an `action` replies `{dialog, result}` once the app has answered too.
    assert_eq!(r["result"]["dialog"]["key"], crate::dialogs::color_balance::KIND, "{r}");
    assert_eq!(r["result"]["dialog"]["fields"]["r"].as_f64(), Some(20.0), "{r}");
    assert_eq!(r["result"].get("result"), Some(&Value::Null), "{r}");
    assert_eq!(fill(&app, ids[0]), "#b38080", "the adjustment applies in its own document");
    assert!(app.held_confirms.is_empty(), "no confirm waits");
}

/// A request that gives a field of a style's options a wrong number and presses OK gets the field's name in English too,
/// and the dialog shows the reason with the field's name in the interface language.
#[test]
fn a_refused_number_names_its_field_in_english() {
    use crate::dialogs::char_style_options::{self, CharStyleOptions};
    use crate::dialogs::para_style_options::ParaStyleOptions;
    use crate::i18n::{in_language, tests::lang, tr};

    let sv = lang("sv");
    for (new, open, field, name) in [
        ("charStyle.new", "ui.charStyleOptions", "size", "Size"),
        ("paraStyle.new", "ui.paraStyleOptions", "left_indent", "Left Indent"),
        ("paraStyle.new", "ui.paraStyleOptions", "word_min", "Word Spacing"),
    ] {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx));
        let ctx = app.ui_ctx.clone().unwrap();
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run(new, json!({"name": "Body", "attrs": {}})).unwrap();
        app.run(open, json!({"name": "Body"})).unwrap();
        let (req, reply) = ControlRequest::new("ui.dialog.set", json!({"fields": [{"field": field, "value": "wide"}], "action": "confirm"}));
        tx.send(req).unwrap();
        in_language(sv, || crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default()));
        assert_eq!(reply.try_recv().ok(), Some(json!({"ok": false, "error": format!("{name} must be a number")})), "{field}");
        let open = app.dialogs().unwrap().with(|h| h.get::<CharStyleOptions>().is_some() || h.get::<ParaStyleOptions>().is_some());
        assert!(open, "{field}: the dialog stays open");
        assert_ne!(tr(sv, name), name);
        // The text that both dialogs put under their rows for this reason.
        let shown = in_language(sv, || char_style_options::reason(&format!("{name} must be a number")));
        assert_eq!(shown.as_str(), format!("{} måste vara ett tal", tr(sv, name)), "{field}");
    }
}

/// The reply to a refused confirm gives the reason in English, and the dialog shows it in the interface language.
#[test]
fn a_held_confirm_gives_the_reason_of_a_refusal_in_english() {
    use crate::i18n::{Lang, in_language, message};
    use craft::ui::dialog::{HeldOk, dialog_id};

    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx));
    let ctx = app.ui_ctx.clone().unwrap();
    app.session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), Some("/drawings/card.vectorcraft".into()));
    app.run("ui.packageDialog", json!({})).unwrap();
    let id = dialog_id("package");
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, "folder", json!(""))).unwrap();
    let reason = "choose a location for the package";
    for (method, params) in [("ui.dialog.confirm", json!({})), ("ui.dialog.set", json!({"fields": [], "action": "confirm"}))] {
        let (req, reply) = ControlRequest::new(method, params);
        tx.send(req).unwrap();
        in_language(Lang::PSEUDO, || crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default()));
        assert_eq!(reply.try_recv().ok(), Some(json!({"ok": false, "error": reason})), "{method}");
        let Some(HeldOk::Refused(shown)) = app.dialogs().unwrap().with(|h| h.held_state(id)) else { panic!("{method}: the dialog keeps its OK") };
        assert_eq!(shown.as_str(), message(Lang::PSEUDO, reason), "{method}");
        assert_ne!(shown.as_str(), reason, "{method}");
    }
}

/// Graph Data stays open after Apply and can apply again. If its graph is deleted, Apply replies with the reason in
/// English and keeps it in the status bar. The sheet shows the translation until the next Apply.
#[test]
fn graph_data_answers_each_apply_and_refuses_after_the_graph_is_deleted() {
    use crate::dialogs::graph_data;
    use crate::i18n::{Lang, in_language, message};
    use craft::ui::dialog::{HeldOk, dialog_id};

    const REASON: &str = "invalid parameters for `graph.setData`: select a graph";
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx));
    let ctx = app.ui_ctx.clone().unwrap();
    let frame = |app: &mut VectorcraftApp| in_language(Lang::PSEUDO, || crate::testing::app_frame(app, &ctx, egui::RawInput::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("graph.create", json!({"type": "column", "x": 0, "y": 0, "width": 200, "height": 150, "csv": ",Series\nCategory,1"})).unwrap();
    graph_data::open(&mut app).unwrap();
    frame(&mut app);
    let id = dialog_id(graph_data::KIND);
    let dialogs = app.dialogs().unwrap();
    for _ in 0..2 {
        let (req, reply) = ControlRequest::new("ui.dialog.confirm", json!({}));
        tx.send(req).unwrap();
        frame(&mut app);
        assert_eq!(reply.try_recv().ok(), Some(json!({"ok": true, "result": null})));
        assert!(dialogs.with(|h| h.open_serial(id).is_some()), "the sheet stays open");
        assert_eq!(dialogs.with(|h| h.held_state(id)), None, "Apply is ready again");
    }

    app.run("edit.clear", json!({})).unwrap();
    let (req, reply) = ControlRequest::new("ui.dialog.confirm", json!({}));
    tx.send(req).unwrap();
    frame(&mut app);
    assert_eq!(reply.try_recv().ok(), Some(json!({"ok": false, "error": REASON})));
    assert_eq!(app.ui.status, REASON);
    dialogs.with(|h| h.set_json_field(&ctx, id, "entry", json!("Edited series"))).unwrap();
    for _ in 0..2 {
        let Some(HeldOk::Refused(shown)) = dialogs.with(|h| h.held_state(id)) else { panic!("Graph Data keeps its refused Apply") };
        assert_eq!(shown.as_str(), message(Lang::PSEUDO, REASON));
        assert_ne!(shown.as_str(), REASON);
        frame(&mut app);
    }
    app.run("edit.undo", json!({})).unwrap();
    let (req, reply) = ControlRequest::new("ui.dialog.confirm", json!({}));
    tx.send(req).unwrap();
    frame(&mut app);
    assert_eq!(reply.try_recv().ok(), Some(json!({"ok": true, "result": null})));
    assert_eq!(dialogs.with(|h| h.held_state(id)), None);
}

/// The confirm of a 3D dialog while another document is the active one replies with the reason in English. The dialog
/// stays open and does not show the reason.
#[test]
fn a_confirm_of_a_three_d_dialog_of_another_document_is_refused_in_english() {
    use crate::i18n::{Lang, in_language};

    const REASON: &str = "Return to the original drawing to apply the effect";
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx));
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    app.run("effect.dialog", json!({"effect": vectorcraft_effects::EXTRUDE, "item": null})).unwrap();
    let id = app.three_d_dialog.as_ref().unwrap().owner().unwrap().0;
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();

    let (req, reply) = ControlRequest::new("ui.dialog.confirm", json!({}));
    tx.send(req).unwrap();
    in_language(Lang::PSEUDO, || crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default()));
    assert_eq!(reply.try_recv().ok(), Some(json!({"ok": false, "error": REASON})));
    let dialogs = app.dialogs().unwrap();
    assert!(dialogs.with(|h| h.open_serial(id).is_some()), "the dialog stays open");
    assert_eq!(dialogs.with(|h| h.held_state(id)), None);
}

/// A dialog tied to another document refuses OK in English and displays the translation. Define Grid also sends the
/// reason to the status bar. Swedish has a plain row for each reason.
#[test]
fn a_dialog_of_another_document_refuses_its_ok_in_english() {
    use crate::dialogs::{artboard_options, document_setup, file_info, layer_options, perspective_grid, print};
    use crate::i18n::{Lang, LangExt as _, in_language, tr};
    use craft::ui::dialog::{HeldOk, dialog_id};

    type Open = fn(&mut VectorcraftApp) -> Result<Value, String>;
    // The last value tells whether the status bar gets the reason too.
    let dialogs: [(&str, Open, &str, bool); _] = [
        (document_setup::KIND, document_setup::open, "Document Setup can only change the document where it was opened.", false),
        ("fileInfo", file_info::open, "File Info can only change the document it was opened for.", false),
        (artboard_options::KIND, artboard_options::open, "Artboard Options can only change the document where it was opened.", false),
        (perspective_grid::KIND, |app| perspective_grid::open(app), "Define Grid can only change the document where it was opened.", true),
        (layer_options::KEY, |app| layer_options::open(app, &json!({})), "Layer Options can only change the document it was opened for.", false),
        ("print", print::open, "Return to the original drawing to print it", false),
    ];
    for lang in [Lang::PSEUDO, Lang::from_code("sv").expect("Swedish is bundled")] {
        for (key, open, reason, in_status) in dialogs {
            let (tx, rx) = std::sync::mpsc::channel();
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx));
            let ctx = app.ui_ctx.clone().unwrap();
            let frame = |app: &mut VectorcraftApp| in_language(lang, || crate::testing::app_frame(app, &ctx, egui::RawInput::default()));
            app.session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);
            open(&mut app).unwrap();
            frame(&mut app);
            app.session.add_document(vectorcraft_doc::Document::new(100.0, 100.0), None);

            let (req, reply) = ControlRequest::new("ui.dialog.confirm", json!({}));
            tx.send(req).unwrap();
            frame(&mut app);
            assert_eq!(reply.try_recv().ok(), Some(json!({"ok": false, "error": reason})), "{key}");
            let state = app.dialogs().unwrap().with(|h| h.held_state(dialog_id(key)));
            let Some(HeldOk::Refused(shown)) = &state else { panic!("{key} keeps its refused OK: {state:?}") };
            assert_eq!(shown.as_str(), tr(lang, reason), "{key}");
            assert_ne!(shown.as_str(), reason, "{key}");
            assert_eq!(app.ui.status == reason, in_status, "{key}: {}", app.ui.status);
            assert_eq!(in_language(lang, || crate::chrome::status_message(&app)) == tr(lang, reason), in_status, "{key}");
        }
    }
}

/// A held confirm whose dialog closes before the app answers its OK replies with an error, and a second confirm
/// sent while the first waits is refused without answering the first.
#[test]
fn a_held_confirm_answers_when_its_dialog_closes_first() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx));
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    crate::dialogs::color_balance::open(&mut app);
    // A pass that runs only the app's logic answers the control requests, but not the held OK.
    let logic = |app: &mut VectorcraftApp, method: &str| {
        let (req, reply) = ControlRequest::new(method, json!({}));
        tx.send(req).unwrap();
        crate::testing::part_frame(app, &ctx, egui::RawInput::default(), |app, ui| app.tick(ui.ctx()));
        reply
    };
    let first = logic(&mut app, "ui.dialog.confirm");
    assert!(first.try_recv().is_err(), "the reply waits for the app's answer");
    let second = logic(&mut app, "ui.dialog.confirm");
    let r = second.try_recv().expect("a second confirm replies at once");
    assert_eq!(r["ok"], false, "a second confirm while the first waits is refused: {r}");
    assert!(first.try_recv().is_err(), "the first confirm still waits");
    let cancel = logic(&mut app, "ui.dialog.cancel");
    assert_eq!(cancel.try_recv().ok().map(|r| r["ok"].clone()), Some(json!(true)));
    let closed = json!({"ok": false, "error": "the dialog closed while its OK waited for the app's answer"});
    assert_eq!(first.try_recv().ok(), Some(closed), "the first confirm replies that the dialog closed");
    assert!(app.held_confirms.is_empty(), "no confirm waits");
}

/// Under a read root, a confirm's reply held on a dialog's OK shows a library the request could not read by the id
/// `ui.inspect` shows for it, even when the library is no longer in use once the app answers.
#[test]
fn a_held_confirm_hides_a_library_hidden_when_it_was_sent() {
    let root = crate::tests_folder::Folder::new("held-before-root");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
    let path = std::env::temp_dir().join("vc-held-before").join("b.svg").to_string_lossy().into_owned();
    let id = format!("loaded/{path}");
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx).with_automation_roots(roots));
    let ctx = app.ui_ctx.clone().unwrap();
    app.ui.color_guide_limit = id.clone();
    crate::dialogs::action_set_options::open_new(&mut app);
    let dialog = craft::ui::dialog::dialog_id("actionSetOptions");
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, "name", json!(format!("from {id}")))).unwrap();
    let (req, reply) = ControlRequest::new("ui.dialog.set", json!({"fields": [], "action": "confirm"}));
    tx.send(req).unwrap();
    // A pass that runs only the app's logic answers the request, but not the held OK.
    crate::testing::part_frame(&mut app, &ctx, egui::RawInput::default(), |app, ui| app.tick(ui.ctx()));
    assert!(reply.try_recv().is_err(), "the reply waits for the app's answer");
    app.ui.color_guide_limit.clear();
    crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
    let r = reply.try_recv().expect("the confirm replies once the app accepts it");
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["dialog"]["fields"]["name"], "from loaded/b.svg", "{r}");
    assert!(app.held_confirms.is_empty(), "no confirm waits");
}

/// Once the app accepts a dialog's held OK, the dialog closes at the next pass. Until then `ui.inspect` does not list
/// it, and a `ui.dialog.confirm` or `ui.dialog.cancel` of it, as `"top"` or by id, is refused instead of answering it
/// again, and Reset does not reach it: the adjustment applies once. While no other hosted dialog is open, a `"top"` set
/// with an answer finds no dialog, and a `"top"` request reaches the Simplify and Smooth sliders and Preferences.
#[test]
fn an_accepted_held_ok_leaves_its_dialog_out_of_automation() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()).with_control(rx));
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"color": "#808080"})).unwrap();
    crate::dialogs::color_balance::open(&mut app);
    let dialog = craft::ui::dialog::dialog_id(crate::dialogs::color_balance::KIND);
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, "r", json!(20))).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    let request = |app: &mut VectorcraftApp, method: &str, params: Value| {
        let (req, _) = ControlRequest::new(method, params);
        let Reply::Done(r) = handle(app, &ctx, &req) else { panic!("expected immediate reply") };
        r
    };
    // The pass's dialog pump answers the held OK after the shell has run the dialogs, and the confirm replies in that
    // pass; the dialog closes at the next pass. One egui pass per frame keeps the frame from running that next pass.
    ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    let (req, reply) = ControlRequest::new("ui.dialog.confirm", json!({}));
    tx.send(req).unwrap();
    crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
    assert_eq!(reply.try_recv().ok().map(|r| r["ok"].clone()), Some(json!(true)), "the confirm replies once the app accepts it");
    let accepted = app.dialogs().unwrap().with(|h| h.held_state(dialog));
    assert_eq!(accepted, Some(craft::ui::dialog::HeldOk::Accepted), "the app accepted the held OK");

    let r = request(&mut app, "ui.inspect", json!({}));
    let listed: Vec<Value> = r["result"]["dialogs"].as_array().unwrap().iter().map(|d| d["key"].clone()).collect();
    assert!(!listed.contains(&json!(crate::dialogs::color_balance::KIND)), "the accepted dialog is not listed: {listed:?}");
    for (method, named) in [("ui.dialog.confirm", json!("top")), ("ui.dialog.cancel", json!("top")), ("ui.dialog.cancel", json!(dialog.value()))] {
        let r = request(&mut app, method, json!({"dialog": named}));
        assert_eq!(r["ok"], false, "{method} {named}: {r}");
    }
    let reset = app.run("ui.dialogReset", json!({}));
    assert!(reset.is_err(), "Reset does not reach the accepted dialog: {reset:?}");
    // A set with an answer as `"top"` finds no open dialog instead of naming the accepted one.
    let r = request(&mut app, "ui.dialog.set", json!({"dialog": "top", "field": "r", "value": 5, "action": "confirm"}));
    assert_eq!(r["error"], json!("no hosted dialog is open"), "{r}");
    // With no other hosted dialog open, `"top"` names the Simplify or Smooth slider.
    for kind in [crate::dialogs::simplify_slider::StripKind::Simplify, crate::dialogs::simplify_slider::StripKind::Smooth] {
        crate::dialogs::simplify_slider::open(&mut app, kind);
        let r = request(&mut app, "ui.dialog.cancel", json!({"dialog": "top"}));
        assert_eq!(r["ok"], true, "{kind:?}: {r}");
        assert!(app.object_dialogs.strip.is_none(), "{kind:?}: the slider closed");
    }
    // With no other hosted dialog open, `"top"` names Preferences.
    crate::prefs_dialog::open(&mut app, None);
    let r = request(&mut app, "ui.dialog.set", json!({"dialog": "top", "field": "__search", "value": "grid"}));
    assert_eq!(r["ok"], true, "{r}");
    crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
    assert!(app.dialogs().unwrap().with(|h| h.stack().is_empty()), "the dialog closed with the accepted answer");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "the adjustment applies once");
    let node = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(rect)).unwrap().clone();
    assert_eq!(node.appearance.fill_paint().color().unwrap().to_hex(), "#b38080");
}

/// Each method of the control table reaches its handler and refuses a param of the wrong type before
/// it changes anything; the app's own commands refuse one too, and omitting it or giving null keeps
/// its default.
#[test]
fn the_method_table_routes_each_method_and_checks_its_params() {
    {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        let listed = input_request(&mut app, "ui.tool.list", json!({}));
        assert_eq!(listed["ok"], true);
        let groups = listed["result"].as_array().unwrap();
        for tool in vectorcraft_tools::addons::GROUPS.iter().flat_map(|group| group.iter()) {
            let matching: Vec<_> = groups.iter().flat_map(|group| group.as_array().unwrap()).filter(|entry| entry["id"] == tool.id).collect();
            assert_eq!(matching.len(), 1, "{}", tool.id);
            assert_eq!(matching[0]["label"], tool.label);
            assert!(matching[0]["shortcut"].is_null());
            let selected = input_request(&mut app, "ui.tool.select", json!({"tool": tool.id}));
            assert_eq!(selected["ok"], true, "{selected}");
            assert_eq!(selected["result"]["tool"], tool.id);
        }
        assert!(app.ui.image_trace_preview);
        for on in [false, true] {
            let r = input_request(&mut app, "ui.set", json!({"imageTracePreview": on}));
            assert_eq!(r["ok"], true, "{r}");
            assert_eq!(app.ui.image_trace_preview, on);
        }
        let r = input_request(&mut app, "engine.execute", json!({"command": "imageTrace.preview", "params": {"on": false}}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(!app.ui.image_trace_preview, "the control channel reaches the command");
        // #3797: `ui.set` `outline` sets the active document's view; without a document it is an
        // error and sets nothing else either.
        for params in [json!({"outline": false}), json!({"outline": true, "grid": true})] {
            let r = input_request(&mut app, "ui.set", params);
            assert_eq!(r["ok"], false, "{r}");
        }
        assert!(!app.ui.view.grid, "nothing is set");
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let r = input_request(&mut app, "ui.set", json!({"outline": true}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(app.outline_view());
        assert_eq!(app.views.iter().map(|v| v.outline).collect::<Vec<_>>(), [false, true], "the other document stays in Preview");
    }
    for (method, params, key) in [
        ("ui.resize", json!({"width": "800"}), "width"),
        ("ui.screenshot", json!({"focus": "no"}), "focus"),
        ("ui.set", json!({"rulers": "true"}), "rulers"),
        ("ui.set", json!({"grid": true, "controlBar": 0}), "controlBar"),
    ] {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        let before = (app.ui.view.rulers, app.ui.view.grid, app.ui.control_bar);
        let r = input_request(&mut app, method, params.clone());
        assert_eq!(r["ok"], false, "{method} {params}: {r}");
        assert!(r["error"].as_str().is_some_and(|e| e.contains(&format!("`{key}`"))), "{method} {params}: {r}");
        assert_eq!((app.ui.view.rulers, app.ui.view.grid, app.ui.control_bar), before, "{method} {params}: nothing is set");
    }
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("view.setZoom", json!({"zoom": 300, "center": [5, 5]})).unwrap();
    let view = |app: &VectorcraftApp| app.view().map(|v| (v.zoom, v.center.x, v.center.y));
    let before = (view(&app), app.ui.screen_mode, app.session.documents().len(), dialog_open(&app), app.ui.open_panel.clone());
    for (id, params, key) in [
        ("view.setZoom", json!({"zoom": "200"}), "zoom"),
        ("view.setZoom", json!({"zoom": 200, "center": [1]}), "center"),
        ("view.setZoom", json!({"zoom": 200, "center": "0,0"}), "center"),
        ("view.screenMode", json!({"mode": "2"}), "mode"),
        ("view.screenMode", json!({"mode": 1.5}), "mode"),
        ("window.panel", json!({"panel": "layers", "toggle": "true"}), "toggle"),
        ("window.panel", json!({"panel": "layers", "toggle": true, "toggleGroup": 1}), "toggleGroup"),
        ("file.revert", json!({"confirmed": "yes"}), "confirmed"),
        ("file.close", json!({"index": "0"}), "index"),
        ("ui.newSwatch", json!({"spot": "true"}), "spot"),
        ("ui.newSwatch", json!({"global": 1}), "global"),
        ("ui.symbolOptions", json!({"edit": 1}), "edit"),
        ("ui.batchDialog", json!({"set": "1"}), "set"),
        ("ui.batchDialog", json!({"action": -1}), "action"),
        ("file.exportSelection", json!({"multiple": "true"}), "multiple"),
    ] {
        let e = app.run(id, params.clone()).unwrap_err();
        assert!(e.contains(&format!("`{key}`")), "{id} {params}: {e}");
        let after = (view(&app), app.ui.screen_mode, app.session.documents().len(), dialog_open(&app), app.ui.open_panel.clone());
        assert_eq!(after, before, "{id} {params}: nothing changes");
    }
    app.run("view.setZoom", json!({"zoom": null, "center": null})).unwrap();
    assert_eq!(app.view().map(|v| v.zoom), Some(crate::state::zoom_from_display_percent(100.0, app.print_ppi())));
}

/// `engine.commands` lists each UI command's default shortcut on this platform: Select Last
/// Selection Tool shows Ctrl+` (`Cmd+~`) on Windows and Linux and none on macOS.
#[test]
fn the_command_list_shows_this_platforms_default_shortcut() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let r = input_request(&mut app, "engine.commands", json!({}));
    let row = r["result"].as_array().unwrap().iter().find(|c| c["id"] == "tool.selectLastSelection").cloned();
    let row = row.unwrap_or_else(|| panic!("listed: {r}"));
    assert_eq!(row["shortcut"], if crate::keymap::platform().is_mac() { "" } else { "Cmd+~" }, "{row}");
    for p in [craft::keymap::Platform::Windows, craft::keymap::Platform::Linux] {
        assert_eq!(crate::shortcut_editor::ui_command_default("tool.selectLastSelection", "Cmd+~", p), "Cmd+~", "{p:?}");
    }
    assert_eq!(crate::shortcut_editor::ui_command_default("tool.selectLastSelection", "Cmd+~", craft::keymap::Platform::Mac), "");
    assert_eq!(crate::shortcut_editor::ui_command_default("view.zoomIn", "Cmd+=", craft::keymap::Platform::Mac), "Cmd+=");
}

/// `ui.render` draws with the canvas's renderer, but as a PNG export draws: every stack of
/// colorized images whole, even right after a canvas frame that left a stack for a later frame
/// (its budget for making stacks' pixels is the canvas frame's alone).
#[test]
fn render_draws_every_stacks_pixels_after_a_canvas_frame_past_its_budget() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    app.session.add_document(crate::testing::two_stacks(), None);
    // The canvas draws on this thread, with room for the lower stack's pixels (two 400-pixel
    // squares) a frame, not for both stacks'.
    app.canvas.worker_started = true;
    crate::canvas::TEST_STACK_BUDGET.with(|b| b.set(400 * 400 * 2));
    let ctx = crate::testing::ui_context();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() };
    let _ = crate::testing::app_frame(&mut app, &ctx, raw);
    crate::canvas::TEST_STACK_BUDGET.with(|b| b.set(vectorcraft_render::STACK_WORK_BUDGET));
    assert!(app.canvas.renderer.stats.stacks_deferred > 0, "the canvas frame left a stack for later");
    // At a scale of its own, so neither stack's pixels are made yet.
    let (req, reply) = ControlRequest::new("ui.render", json!({"scale": 0.5}));
    tx.send(req).unwrap();
    app.run_control(&ctx);
    let r = reply.try_recv().unwrap();
    assert_eq!(app.canvas.renderer.stats.stacks_deferred, 0, "ui.render makes every stack's pixels: {r}");
    let got = vectorcraft_format::base64_decode(r["result"]["pngBase64"].as_str().unwrap()).unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let opts = vectorcraft_render::encode::RasterExportOptions { background: Some([255; 3]), ..Default::default() }
        .render_options(vectorcraft_render::encode::RasterFormat::Png);
    let want = vectorcraft_render::Renderer::new().render_region_with(&doc, doc.artboards[0].rect, 0.5, &opts).to_png().unwrap();
    assert!(got == want, "ui.render draws as a renderer with no budget does");
}

/// A frame whose first pass egui discards reports both passes and the reason once the next frame's
/// input has run, and a frame that asks for a rerun in every pass lists the request egui denied.
#[test]
fn a_discarded_pass_counts_in_the_frame_and_names_its_reason() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    host_frame(&mut app, &ctx, egui::RawInput::default(), |_| {});
    host_frame(&mut app, &ctx, egui::RawInput::default(), |ctx| {
        if ctx.current_pass_index() == 0 {
            ctx.request_discard("perf test discard");
        }
    });
    next_input(&mut app, &ctx);
    let spans = &app.spans;
    assert_eq!(spans.passes, 2, "{spans:?}");
    assert_eq!(spans.discard_reasons.len(), 1, "{spans:?}");
    assert!(spans.discard_reasons[0].ends_with(" perf test discard"), "{spans:?}");
    assert!(spans.discard_reasons[0].starts_with("tests.rs:"), "the reason names the file without its folders: {spans:?}");
    // The next frame without a discard reports one pass and no reasons.
    host_frame(&mut app, &ctx, egui::RawInput::default(), |_| {});
    next_input(&mut app, &ctx);
    assert_eq!((app.spans.passes, app.spans.discard_reasons.len()), (1, 0), "{:?}", app.spans);
    // A request in every pass: the last one, which egui's pass limit denies, is listed too.
    host_frame(&mut app, &ctx, egui::RawInput::default(), |ctx| ctx.request_discard("perf test discard"));
    next_input(&mut app, &ctx);
    assert!(app.spans.passes > 1, "{:?}", app.spans);
    assert_eq!(app.spans.discard_reasons.len(), app.spans.passes, "{:?}", app.spans);
}

/// A window's canvas time adds up within one pass, a later pass of that window (a rerun) replaces
/// it, and the frame's `canvasMs` adds up each window's last pass.
#[test]
fn canvas_time_keeps_each_windows_last_pass() {
    let mut spans = crate::caches::FrameSpans::default();
    let (main, floating) = (egui::ViewportId::ROOT, egui::ViewportId::from_hash_of("floating document"));
    spans.add_canvas(main, 1, 2.0);
    spans.add_canvas(main, 1, 1.0);
    spans.add_canvas(floating, 4, 8.0);
    spans.add_canvas(floating, 5, 0.5);
    spans.next_passes = 1;
    spans.publish();
    assert_eq!(spans.canvas_ms, 3.5, "{spans:?}");
    // A frame that ran no pass of the main window publishes nothing.
    spans.add_canvas(main, 2, 9.0);
    spans.publish();
    assert_eq!(spans.canvas_ms, 3.5, "{spans:?}");
}

/// `ui.menu.invoke` of the two options rows of View › Snapping opens their dialogs, as a click on them does, and OK
/// sets the options. With params it sets them at once, and `engine.execute` reads them; neither opens a dialog.
#[test]
fn invoking_a_snapping_options_row_opens_its_dialog() {
    let new_app = || crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    for (id, kind, field) in [
        ("view.snapToPixel.options", crate::dialogs::pixel_snap_options::KIND, "moving"),
        ("view.snapToGlyph.options", crate::dialogs::glyph_snap_options::KIND, "bounds"),
    ] {
        for request in [json!({"command": id}), json!({"command": id, "params": null}), json!({"command": id, "params": {}})] {
            let mut app = new_app();
            let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", request.clone());
            assert_eq!((&r["ok"], &r["result"]), (&json!(true), &Value::Null), "{request}: {r}");
            let dialog = crate::tests::picks::open_dialogs(&app).pop().unwrap_or_else(|| panic!("{request} opens a dialog"));
            assert_eq!(dialog.key.as_deref(), Some(kind), "{request}");
            crate::tests::picks::answer_dialog(&mut app, dialog.id, &[(field, json!(false))], true);
            assert!(!dialog_open(&app), "{request}");
            assert_eq!(app.session.execute(id, &json!({})).unwrap()[field], json!(false), "{request}");
        }

        let mut app = new_app();
        let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": id, "params": {field: false}}));
        assert_eq!(r["result"][field], json!(false), "{id}: {r}");
        let r = crate::testing::control_reply(&mut app, "engine.execute", json!({"command": id, "params": {}}));
        assert_eq!(r["result"][field], json!(false), "{id}: {r}");
        assert!(!dialog_open(&app), "{id}");

        app.ui_ctx = None;
        let r = input_request(&mut app, "ui.menu.invoke", json!({"command": id}));
        assert_eq!(r["ok"], false, "{id} without a window is an error: {r}");
    }
}

#[test]
fn invoking_construction_guide_angles_refuses_a_set_while_guides_are_off() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("prefs.set", json!({"key": "constructionAngles", "value": "60° Angles"})).unwrap();
    app.run("prefs.set", json!({"key": "constructionGuides", "value": false})).unwrap();
    let id = crate::menus::smart_guides::ANGLES;
    let set = json!({"command": id, "params": {"angles": "30° Angles"}});
    let read = json!({"command": id, "params": {}});

    let r = input_request(&mut app, "ui.menu.invoke", set.clone());
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"], "turn on Construction Guides first");
    assert_eq!(app.session.prefs.construction_angles, "60° Angles");

    let r = input_request(&mut app, "ui.menu.invoke", read.clone());
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["angles"], "60° Angles");

    let r = input_request(&mut app, "engine.execute", set);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(app.session.prefs.construction_angles, "30° Angles");
    let r = input_request(&mut app, "engine.execute", read);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["angles"], "30° Angles");

    app.run("prefs.set", json!({"key": "constructionGuides", "value": true})).unwrap();
    let r = input_request(&mut app, "ui.menu.invoke", json!({"command": id, "params": {"angles": "45° Angles"}}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(app.session.prefs.construction_angles, "45° Angles", "with Construction Guides on, the row sets the angles");
}

/// `ui.menu.invoke` of the row that asks for a rotation step opens its dialog, as a click on it does, and
/// `engine.execute` reads the step. While the angle ticks are off, the row of their step is refused and Shift's opens.
#[test]
fn invoking_a_rotation_step_row_opens_its_dialog() {
    use crate::menus::smart_guides::{SHIFT_STEP, TICK_STEP};
    for (id, ticks, opens) in [(TICK_STEP, true, true), (TICK_STEP, false, false), (SHIFT_STEP, false, true)] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        app.run("prefs.set", json!({"key": "rotationAngleTicks", "value": ticks})).unwrap();
        app.run(id, json!({"angle": 30})).unwrap();
        let r = crate::testing::control_reply(&mut app, "engine.execute", json!({"command": id, "params": {}}));
        assert_eq!(r["result"], json!({"angle": 30.0}), "{id}: {r}");
        assert!(!dialog_open(&app), "{id}");
        let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": id}));
        assert_eq!(r["ok"], opens, "{id} with the ticks {ticks}: {r}");
        assert_eq!(dialog_open(&app), opens, "{id} with the ticks {ticks}");
        if !opens {
            assert_eq!(r["error"], "turn on Angle Ticks While Rotating first");
        }
    }
}

/// The rotation step dialog rejects out-of-range angle values from automation and keeps its current value.
#[test]
fn setting_a_rotation_step_dialog_angle_out_of_range_is_refused() {
    use crate::menus::smart_guides::SHIFT_STEP;
    use crate::testing::control_reply;

    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    app.run(SHIFT_STEP, json!({"angle": 22.5})).unwrap();
    let r = control_reply(&mut app, "ui.menu.invoke", json!({"command": SHIFT_STEP}));
    assert_eq!(r["ok"], true, "{r}");
    for angle in [0, 181] {
        let r = control_reply(&mut app, "ui.dialog.set", json!({"dialog": "top", "field": "angle", "value": angle}));
        assert_eq!(r["ok"], false, "{r}");
        assert!(r["error"].as_str().is_some_and(|error| error.starts_with(&format!("`angle` can't take {angle}"))), "{r}");
        let dialog = crate::tests::picks::open_dialogs(&app).pop().expect("the rotation step dialog");
        assert_eq!(dialog.fields.unwrap()["angle"], json!(22.5));
    }
}

#[test]
fn invoking_the_angle_tick_step_with_a_value_requires_angle_ticks() {
    use crate::menus::smart_guides::TICK_STEP;

    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    app.session.prefs.rotation_angle_ticks = false;
    app.session.prefs.rotation_tick_step = 15.0;
    let params = json!({"command": TICK_STEP, "params": {"angle": 30}});

    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", params.clone());
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"], "turn on Angle Ticks While Rotating first");
    assert_eq!(app.session.prefs.rotation_tick_step, 15.0);
    assert!(!dialog_open(&app));

    app.session.prefs.rotation_angle_ticks = true;
    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", params);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(app.session.prefs.rotation_tick_step, 30.0);
    assert!(!dialog_open(&app));
}

#[test]
fn invoking_a_snapping_options_row_applies_a_pending_tool_edit() {
    for (id, kind) in [
        ("view.snapToPixel.options", crate::dialogs::pixel_snap_options::KIND),
        ("view.snapToGlyph.options", crate::dialogs::glyph_snap_options::KIND),
    ] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        start_shape_builder_merge(&mut app);
        assert!(app.session.tool_editing(), "{id}");

        let r = input_request(&mut app, "ui.menu.invoke", json!({"command": id}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(!app.session.tool_editing(), "{id}");
        let merged = app.session.doc().unwrap().history.undo.last().map(|e| e.label.clone());
        assert_eq!(merged.as_deref(), Some("Shape Builder"), "{id}");
        assert!(crate::tests::picks::open_dialogs(&app).iter().any(|dialog| dialog.key.as_deref() == Some(kind)), "{id}");
    }
}
