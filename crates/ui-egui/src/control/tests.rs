use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use craft::automation::{ControlRequest, Reply};

use super::{handle, inspect};
use crate::{Services, VectorcraftApp};

/// Whether a dialog is open on the app's window.
fn dialog_open(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|host| host.with(|h| !h.open_dialogs().is_empty()))
}

fn input_request(app: &mut VectorcraftApp, method: &str, params: Value) -> Value {
    let (req, _) = ControlRequest::new(method, params);
    let Reply::Done(r) = handle(app, &crate::testing::ui_context(), &req) else { panic!("expected immediate reply") };
    r
}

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
        assert!(super::unreadable_absolute("/outside/root/x"));
        assert!(super::unreadable_absolute("file:///outside/root/x"));
        assert!(super::unreadable_absolute("FILE:///outside/root/x"));
        assert!(super::unreadable_absolute("file://other-host/share/x"));
        let url = if inside.starts_with('/') { format!("File://{inside}") } else { format!("File:///{}", inside.replace('\\', "/")) };
        assert!(!super::unreadable_absolute(&url), "{url}");
        assert!(super::readable_value(&url), "{url}");
        let escaped = url.replacen("/in/a.svg", "/%69n/a.svg", 1);
        assert!(!super::unreadable_absolute(&escaped) && super::readable_value(&escaped), "{escaped}");
        assert!(super::unreadable_absolute("file:///outside%2Froot/x"));
        assert!(!super::unreadable_absolute(""));
        assert!(!super::unreadable_absolute("keep"));
        assert!(!super::unreadable_absolute(&inside));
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
        super::leave_out_unreadable_params(params.as_object_mut().unwrap(), vectorcraft_engine::cmd::ParamsPlace::top(None));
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
    assert!(!super::unreadable_absolute("file://host/share/a.svg"));
    assert!(super::readable_value("file://host/share/a.svg"));
    let mut params = json!({"path": "file://host/share/a.svg", "list": ["file://host/share/b.svg"]});
    let fields = params.as_object_mut().unwrap();
    super::leave_out_unreadable_params(fields, vectorcraft_engine::cmd::ParamsPlace::top(None));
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
                super::leave_out_unreadable_params(params.as_object_mut().unwrap(), ParamsPlace::of(id));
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
        assert!(!super::readable(path) && super::unreadable_absolute(path));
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

/// `ui.inspect` and `ui.docking` show a hidden library whose file is at the top of the file system
/// (`/b.svg`) as `loaded/b.svg`, with its separator.
#[test]
fn a_hidden_library_at_the_top_of_the_file_system_keeps_its_shown_id() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let panel = "library:swatches:loaded//b.svg".to_string();
    app.ui.color_guide_limit = "loaded//b.svg".to_string();
    app.ui.open_panel = Some(panel);
    let root = crate::tests_folder::Folder::new("top-level-library");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
    let (inspected, docking) = vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        (input_request(&mut app, "ui.inspect", json!({})), input_request(&mut app, "ui.docking", json!({})))
    });
    assert_eq!(inspected["result"]["ui"]["color_guide_limit"], "loaded/b.svg", "{inspected}");
    assert_eq!(inspected["result"]["ui"]["open_panel"], "library:swatches:loaded/b.svg", "{inspected}");
    assert_eq!(docking["result"]["flyout"], "library:swatches:loaded/b.svg", "{docking}");
}

/// `ui.inspect` shows a recovery folder outside the read root that the status text names (a failed
/// recovery copy) by its folder name, also in the paths under it: the folder in use, and one a
/// failure named before the preference moved on. A readable one stays.
#[test]
fn a_recovery_folder_outside_the_read_root_is_hidden_in_the_status() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.session.recovery.set_default_folder(Some("/outside/recovery".into()));
    let root = crate::tests_folder::Folder::new("recovery-status");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
    let inspect = |app: &mut VectorcraftApp, status: String| {
        app.ui.status = status;
        let reply = vectorcraft_engine::file_access::confine(roots.as_ref(), || input_request(app, "ui.inspect", json!({})));
        reply["result"]["ui"]["status"].clone()
    };
    let status = "Couldn't save recovery data: /outside/recovery/a-1 is not a folder. Copies go to /outside/recovery".to_string();
    assert_eq!(inspect(&mut app, status), "Couldn't save recovery data: recovery/a-1 is not a folder. Copies go to recovery");
    let inside = root.as_path().join("copies").to_string_lossy().into_owned();
    app.session.prefs.recovery_folder = inside.clone();
    app.recovery.named = vec!["/outside/earlier".into()];
    assert_eq!(inspect(&mut app, "Copies go to /outside/earlier".into()), "Copies go to earlier");
    assert_eq!(inspect(&mut app, format!("Copies go to {inside}")), json!(format!("Copies go to {inside}")));
}

/// `ui.inspect` shows a file on the way to a recovery folder outside the read root, which a failed
/// recovery copy names, by its name, and a missing folder on the way too. A path that only begins or
/// only ends with a folder on the way stays.
#[test]
fn a_file_on_the_way_to_a_recovery_folder_outside_the_read_root_is_hidden_in_the_status() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let outside = crate::tests_folder::Folder::new("recovery-in-the-way");
    let file = outside.file("private", b"a file");
    let folder = std::path::Path::new(&file).join("recovery").to_string_lossy().into_owned();
    app.session.recovery.set_default_folder(Some(folder));
    let root = crate::tests_folder::Folder::new("recovery-in-the-way-root");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[]).unwrap();
    let inspect = |app: &mut VectorcraftApp, status: String| {
        app.ui.status = status;
        let reply = vectorcraft_engine::file_access::confine(roots.as_ref(), || input_request(app, "ui.inspect", json!({})));
        reply["result"]["ui"]["status"].clone()
    };
    let status = format!("Couldn't save recovery data: {file} is not a folder");
    assert_eq!(inspect(&mut app, status), "Couldn't save recovery data: private is not a folder");
    let missing = outside.join("gone");
    let folder = missing.join("recovery").to_string_lossy().into_owned();
    app.session.recovery.set_default_folder(Some(folder));
    let status = format!("Couldn't save recovery data: couldn't make {}", missing.display());
    assert_eq!(inspect(&mut app, status), "Couldn't save recovery data: couldn't make gone");
    let under = format!("Copies go near {}", outside.join("other.svg").display());
    assert_eq!(inspect(&mut app, under.clone()), json!(under));
    let longer = format!("Copies go near /work{}", missing.display());
    assert_eq!(inspect(&mut app, longer.clone()), json!(longer));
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

#[test]
fn preferences_keep_their_draft_when_a_field_is_refused() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    crate::prefs_dialog::open(&mut app, Some("General"));
    let before = crate::prefs_dialog::fields(&app).unwrap();
    let tips = before["showToolTips"].as_bool().unwrap();
    for (field, error) in [("unknownPreference", "unknown preference"), ("invertTextSelection", "cannot invert")] {
        let reply = input_request(
            &mut app,
            "ui.dialog.set",
            json!({"dialog": "preferences", "fields": [
                {"field": "showToolTips", "value": !tips},
                {"field": "__category", "value": "Type"},
                {"field": "__search", "value": "text"},
                {"field": field, "value": true}
            ]}),
        );
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(reply["error"].as_str().unwrap().contains(error), "{reply}");
        assert_eq!(crate::prefs_dialog::fields(&app).unwrap(), before);
    }
}

/// `ui.dialog.set {fields, action}` confirms or cancels the dialog it set the fields in, within the
/// same request. A bad `action` or a refused field sets nothing and leaves the dialog open.
#[test]
fn dialog_set_with_an_action_answers_the_same_dialog() {
    use craft::ui::dialog::{DialogId, DialogResult};
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind};

    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    let open = |app: &mut VectorcraftApp| -> DialogId {
        let dialog = HostedParamDialog::new(&ctx, "note", DialogFields::from_pairs([("text", "a")]), |_| {
            ParamDialog::new("note", "Note", vec![Param::new("text", "Text:", ParamKind::text(""))])
        });
        app.dialogs().expect("a window").with(|h| h.open(dialog))
    };
    let text = |app: &VectorcraftApp, id: DialogId| {
        app.dialogs().expect("a window").with(|h| h.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().text("text").map(str::to_owned)))
    };
    let taken = |app: &VectorcraftApp, id: DialogId| app.dialogs().expect("a window").with(|h| h.take_by_id::<HostedParamDialog>(id));
    let request = |app: &mut VectorcraftApp, params: Value| {
        let (req, _) = ControlRequest::new("ui.dialog.set", params);
        let Reply::Done(r) = handle(app, &ctx, &req) else { panic!("expected immediate reply") };
        r
    };
    let id = open(&mut app);
    for params in [
        json!({"fields": [{"field": "text", "value": "b"}], "action": "ok"}),
        json!({"fields": [{"field": "text", "value": "b"}], "action": true}),
        json!({"fields": [{"field": "text", "value": "b"}], "action": null}),
        json!({"fields": [{"field": "text", "value": "b"}, {"field": "nope", "value": 1}], "action": "confirm"}),
    ] {
        let r = request(&mut app, params.clone());
        assert_eq!(r["ok"], false, "{params}: {r}");
        assert_eq!(text(&app, id).as_deref(), Some("a"), "{params}: the dialog stays open as it was");
    }
    let r = request(&mut app, json!({"fields": [{"field": "text", "value": "b"}], "action": "confirm"}));
    assert_eq!(r["ok"], true, "{r}");
    // The reply is `{dialog, result}`: the dialog as the set left it, and the reply to confirm.
    assert_eq!(r["result"]["dialog"]["id"], id.value().to_string(), "{r}");
    assert_eq!(r["result"]["dialog"]["fields"]["text"], "b", "{r}");
    assert_eq!(r["result"].get("result"), Some(&Value::Null), "{r}");
    let Some(DialogResult::Ok(answer)) = taken(&app, id) else { panic!("confirmed in the same request") };
    assert_eq!(answer.fields.text("text"), Some("b"), "the answer holds the field set with it");
    let id = open(&mut app);
    let r = request(&mut app, json!({"fields": [{"field": "text", "value": "c"}], "action": "cancel"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["dialog"]["fields"]["text"], "c", "{r}");
    assert_eq!(r["result"].get("result"), Some(&Value::Null), "{r}");
    assert!(matches!(taken(&app, id), Some(DialogResult::Cancel)), "canceled in the same request");
    // A dialog named by its id as a number replies with that dialog too, with an `action` and without one.
    let id = open(&mut app);
    let r = request(&mut app, json!({"dialog": id.value(), "field": "text", "value": "d"}));
    assert_eq!(r["result"]["id"], id.value().to_string(), "{r}");
    let r = request(&mut app, json!({"dialog": id.value(), "field": "text", "value": "e", "action": "cancel"}));
    assert_eq!(r["result"]["dialog"]["id"], id.value().to_string(), "{r}");
    assert_eq!(r["result"]["dialog"]["fields"]["text"], "e", "{r}");
    assert!(matches!(taken(&app, id), Some(DialogResult::Cancel)), "canceled in the same request");
    let r = request(&mut app, json!({"fields": [], "action": "confirm"}));
    assert_eq!(r["ok"], false, "no dialog open: {r}");
}

/// While a dialog whose held OK the app accepted waits for the next pass to close it, `ui.dialog.set {action}` treats
/// it as automation does: `"top"` names the dialog under it, Preferences takes a request for the top dialog when no
/// other hosted dialog is open, and an answer to its parent is refused before any field of the parent is set.
#[test]
fn dialog_set_with_an_action_skips_a_dialog_whose_ok_was_accepted() {
    use craft::ui::dialog::{DialogId, DialogResult};
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind};

    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    let note = |key: &'static str, held: bool| {
        let dialog = HostedParamDialog::new(&ctx, key, DialogFields::from_pairs([("text", "a")]), move |_| {
            ParamDialog::new(key, "Note", vec![Param::new("text", "Text:", ParamKind::text(""))])
        });
        if held { dialog.held_ok() } else { dialog }
    };
    let text = |app: &VectorcraftApp, id: DialogId| {
        app.dialogs().expect("a window").with(|h| h.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().text("text").map(str::to_owned)))
    };
    let request = |app: &mut VectorcraftApp, params: Value| {
        let (req, _) = ControlRequest::new("ui.dialog.set", params);
        let Reply::Done(r) = handle(app, &ctx, &req) else { panic!("expected immediate reply") };
        r
    };
    // The app accepts the held OK of `over`; the host closes it at its next run.
    let accept = |app: &mut VectorcraftApp, over: DialogId| {
        app.dialogs().expect("a window").with(|h| {
            assert!(craft::automation::dialogs::dialog_method(h, &ctx, "ui.dialog.confirm", &json!({"dialog": over.value()})).is_some());
            let held = h.get_dyn_mut(over).and_then(|d| d.downcast_mut::<HostedParamDialog>()).expect("the held dialog is open");
            assert!(held.take_ok().is_some(), "OK filed the answer for the app");
            held.answer_ok(Ok(()));
        });
    };

    let under = app.dialogs().expect("a window").with(|h| h.open(note("under", false)));
    let over = app.dialogs().expect("a window").with(|h| h.open(note("over", true)));
    accept(&mut app, over);
    for dialog in [json!(over.value()), json!(over.value().to_string())] {
        let r = request(&mut app, json!({"dialog": dialog, "field": "text", "value": "b"}));
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(text(&app, over).as_deref(), Some("a"), "the unreachable dialog keeps its fields");
    }
    let r = request(&mut app, json!({"dialog": "top", "fields": [{"field": "text", "value": "b"}], "action": "cancel"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["result"]["dialog"]["id"], under.value().to_string(), "`top` is the dialog under the accepted one: {r}");
    assert!(app.dialogs().expect("a window").with(|h| matches!(h.take_by_id::<HostedParamDialog>(under), Some(DialogResult::Cancel))));
    assert_eq!(text(&app, over).as_deref(), Some("a"), "the accepted dialog keeps its fields");
    // With only the accepted dialog left, Preferences takes a request for the top dialog.
    crate::prefs_dialog::open(&mut app, None);
    let r = request(&mut app, json!({"field": "__search", "value": "grid"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(crate::prefs_dialog::fields(&app).map(|f| f["__search"].clone()), Some(json!("grid")), "{r}");
    let r = request(&mut app, json!({"dialog": "preferences", "fields": [], "action": "cancel"}));
    assert_eq!(r["ok"], true, "{r}");

    let parent = app.dialogs().expect("a window").with(|h| h.open(note("parent", false)));
    let child = app.dialogs().expect("a window").with(|h| h.open_child(note("child", true), parent));
    accept(&mut app, child);
    for action in ["cancel", "confirm"] {
        let r = request(&mut app, json!({"dialog": parent.value(), "fields": [{"field": "text", "value": "c"}], "action": action}));
        assert_eq!(r["ok"], false, "{action}: {r}");
        assert_eq!(text(&app, parent).as_deref(), Some("a"), "{action}: the refused answer sets no field");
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

/// #1004: `ui.render` (the MCP `screenshot` of a connected app) renders the artboard asked
/// for, at the scale asked for; the first without one.
#[test]
fn render_takes_the_artboard_asked_for() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    let mut request = |method: &str, params: Value| {
        let (req, reply) = ControlRequest::new(method, params);
        tx.send(req).unwrap();
        app.run_control(&crate::testing::ui_context());
        reply.try_recv().unwrap()
    };
    let new = json!({"width": 64, "height": 64, "units": "Points", "artboards": 2});
    request("engine.execute", json!({"command": "file.new", "params": new}));
    let board = json!({"index": 1, "x": 100, "y": 0, "width": 96, "height": 48});
    let r = request("engine.execute", json!({"command": "artboard.setProps", "params": board}));
    assert_eq!(r["ok"], true, "{r}");
    for (params, size) in [
        (json!({}), [64, 64]),
        (json!({"artboard": 0}), [64, 64]),
        (json!({"artboard": 1}), [96, 48]),
        (json!({"artboard": 1, "scale": 0.5}), [48, 24]),
    ] {
        let r = request("ui.render", params.clone());
        let got = [&r["result"]["width"], &r["result"]["height"]].map(Value::as_u64);
        assert_eq!(got, size.map(Some), "{params}: {r}");
    }
    assert!(request("ui.render", json!({"artboard": 2}))["error"].is_string());
    for (params, key) in [
        (json!({"artboard": "1"}), "artboard"),
        (json!({"artboard": -1}), "artboard"),
        (json!({"scale": "0.5"}), "scale"),
        (json!({"traceViews": 1}), "traceViews"),
        (json!({"data": "yes"}), "data"),
    ] {
        let r = request("ui.render", params.clone());
        assert!(r["error"].as_str().is_some_and(|e| e.contains(&format!("`{key}`"))), "{params}: {r}");
    }
    let r = request("ui.render", json!({"artboard": null, "scale": null}));
    assert_eq!([&r["result"]["width"], &r["result"]["height"]].map(Value::as_u64), [Some(64), Some(64)], "null keeps the default: {r}");
}

/// `ui.render` warns as a PNG export does when an image couldn't be decoded and when a Rasterize
/// image was made at the resolution of the drawing around it, also when it writes a file, and says
/// nothing when neither happened.
#[test]
fn render_warns_of_an_undecodable_image_and_a_rasterize_band_fallback() {
    let (tx, rx) = std::sync::mpsc::channel();
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = written.clone();
    let services = Services {
        write: Some(Box::new(move |path: &str, _: &[u8]| {
            sink.lock().unwrap().push(path.to_string());
            Ok(())
        })),
        ..Services::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services).with_control(rx);
    let request = |app: &mut VectorcraftApp, method: &str, params: Value| {
        let (req, reply) = ControlRequest::new(method, params);
        tx.send(req).unwrap();
        app.run_control(&crate::testing::ui_context());
        reply.try_recv().unwrap()
    };
    let new = json!({"width": 1100, "height": 80, "units": "Points"});
    request(&mut app, "engine.execute", json!({"command": "file.new", "params": new}));
    let r = request(&mut app, "ui.render", json!({}));
    assert_eq!(r["result"].get("warnings"), None, "{r}");

    // A red PNG whose pixel data is cut short after the first `IDAT` chunk's type, as a document
    // saved with a damaged image holds it: the renderer can't decode it, so it draws nothing.
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 30, 30, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let placed = app.session.execute("file.place", &json!({"name": "cut.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    let id = vectorcraft_doc::NodeId(placed["ids"][0].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    let Some(vectorcraft_doc::NodeKind::Image(im)) = doc.node(id).map(|n| &n.kind) else { panic!("{id:?} is not an image") };
    let mut bytes = doc.images[&im.key].bytes.to_vec();
    let idat = bytes.windows(4).position(|w| w == b"IDAT").unwrap();
    bytes.truncate(idat + 8);
    let cut = vectorcraft_doc::ImageBlob::new("image/png", bytes);
    let key = cut.content_key();
    doc.images.insert(key.clone(), cut);
    if let Some(vectorcraft_doc::NodeKind::Image(im)) = doc.node_mut(id).map(|n| &mut n.kind) {
        im.key = key;
    }
    app.session.execute("paint.setStroke", &json!({"none": true})).unwrap();
    app.session.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 1000, "height": 1})).unwrap();
    // At 2400 ppi the image is wider than the band limit, so it is made at the drawing's resolution.
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    app.session.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();

    let warnings = json!([
        "an image couldn't be decoded and is missing from the picture",
        "a Rasterize image could not be drawn on its own grid and was made at the resolution of the drawing around it",
    ]);
    let exported = app.session.execute("document.export", &json!({"format": "png", "background": "white"})).unwrap();
    assert_eq!(exported["warnings"], warnings, "a PNG export's warnings: {}", exported["warnings"]);
    let r = request(&mut app, "ui.render", json!({}));
    assert_eq!(r["result"]["warnings"], warnings, "ui.render warns as a PNG export does: {}", r["result"]["warnings"]);
    let r = request(&mut app, "ui.render", json!({"path": "shot.png"}));
    assert_eq!(r["result"]["warnings"], warnings, "ui.render with a path: {}", r["result"]["warnings"]);
    assert_eq!(*written.lock().unwrap(), ["shot.png"]);
}

/// `ui.render` draws the artboard's background color behind its art, without the color of another
/// artboard that overlaps it, and leaves out the temporary layer of symbol editing: every pixel is
/// a PNG export's.
#[test]
fn render_draws_artboard_colors_and_leaves_out_the_editing_layer() {
    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    for (command, params) in [
        ("file.new", json!({"width": 60, "height": 40, "units": "Points", "artboards": 2})),
        ("artboard.setProps", json!({"index": 0, "color": "#ff0000"})),
        ("artboard.setProps", json!({"index": 1, "x": 30, "y": 0, "width": 60, "height": 40, "color": "#0000ff"})),
        ("paint.setFill", json!({"color": "#000000"})),
        ("paint.setStroke", json!({"none": true})),
        ("shape.rectangle", json!({"x": 5, "y": 5, "width": 10, "height": 10})),
        ("symbol.new", json!({"name": "Box"})),
        // The editing layer holds a copy of the symbol's art around (45, 30), where no instance is.
        ("symbol.edit", json!({"name": "Box", "x": 45, "y": 30})),
    ] {
        app.session.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"));
    }
    let pixels = |v: &Value| image::load_from_memory(&vectorcraft_format::base64_decode(v.as_str().unwrap()).unwrap()).unwrap().to_rgb8();
    let render = |app: &mut VectorcraftApp, board: u32| {
        let (req, reply) = ControlRequest::new("ui.render", json!({"artboard": board}));
        tx.send(req).unwrap();
        app.run_control(&crate::testing::ui_context());
        pixels(&reply.try_recv().unwrap()["result"]["pngBase64"])
    };
    let first = render(&mut app, 0);
    assert_eq!(first.get_pixel(2, 2).0, RED, "the first artboard's color");
    assert_eq!(first.get_pixel(10, 10).0, [0, 0, 0], "the instance over it");
    assert_eq!(first.get_pixel(45, 30).0, RED, "neither the editing layer nor the second artboard's color");
    let second = render(&mut app, 1);
    assert_eq!(second.get_pixel(2, 2).0, BLUE, "the second artboard's color");
    for (board, drawn) in [(0, &first), (1, &second)] {
        let p = json!({"format": "png", "background": "white", "artboard": board});
        let exported = pixels(&app.session.execute("document.export", &p).unwrap()["dataBase64"]);
        assert!(*drawn == exported, "artboard {board}: the pixels of a PNG export");
    }
}

/// `ui.render` draws pure CMYK black as Appearance of Black › Printing / Exporting (`blackOutput`)
/// sets it, whatever the canvas shows (`blackOnScreen`): every pixel is a PNG export's.
#[test]
fn render_draws_pure_cmyk_black_as_the_black_output_preference_sets_it() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    for (command, params) in [
        ("file.new", json!({"width": 20, "height": 20, "units": "Points", "colorMode": "cmyk"})),
        ("paint.setFill", json!({"color": {"c": 0, "m": 0, "y": 0, "k": 1}})),
        ("paint.setStroke", json!({"none": true})),
        ("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 20})),
    ] {
        app.session.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"));
    }
    let pixels = |v: &Value| image::load_from_memory(&vectorcraft_format::base64_decode(v.as_str().unwrap()).unwrap()).unwrap().to_rgb8();
    for (output, screen) in [("accurate", "rich"), ("rich", "accurate")] {
        app.session.execute("prefs.set", &json!({"key": "blackOutput", "value": output})).unwrap();
        app.session.execute("prefs.set", &json!({"key": "blackOnScreen", "value": screen})).unwrap();
        let (req, reply) = ControlRequest::new("ui.render", json!({}));
        tx.send(req).unwrap();
        app.run_control(&crate::testing::ui_context());
        let drawn = pixels(&reply.try_recv().unwrap()["result"]["pngBase64"]);
        assert_eq!(drawn.get_pixel(5, 10).0 == [0, 0, 0], output == "rich", "{output}: {:?}", drawn.get_pixel(5, 10));
        let exported = pixels(&app.session.execute("document.export", &json!({"format": "png", "background": "white"})).unwrap()["dataBase64"]);
        assert!(drawn == exported, "{output}: the pixels of a PNG export");
    }
}

/// `ui.render` draws a linked image from its file, as a PNG export does, and its preview when the
/// file can't be read, and gives the export's warnings in its order: type that doesn't fit its
/// frame, a stroke outline drawn with its inner lobes, type in a missing font, and a linked file
/// drawn from its preview.
#[test]
fn render_draws_linked_files_and_warns_of_type_as_a_png_export_does() {
    const RED: [u8; 3] = [230, 20, 20];
    const BLUE: [u8; 3] = [20, 20, 230];
    // An image this large is saved as a preview, not as its pixels.
    let one_color_png = |rgb: [u8; 3]| {
        let mut png = Vec::new();
        image::RgbImage::from_pixel(600, 300, image::Rgb(rgb)).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png
    };
    let dir = vectorcraft_testkit::TempDir::new("control-render-linked");
    let pic = dir.join("photo.png").to_string_lossy().into_owned();
    let saved = dir.join("poster.vectorcraft").to_string_lossy().into_owned();
    std::fs::write(&pic, one_color_png(RED)).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    let centre = |app: &mut VectorcraftApp| {
        let (req, reply) = ControlRequest::new("ui.render", json!({}));
        tx.send(req).unwrap();
        app.run_control(&crate::testing::ui_context());
        let r = reply.try_recv().unwrap()["result"].clone();
        let png = vectorcraft_format::base64_decode(r["pngBase64"].as_str().unwrap_or_else(|| panic!("no image in {r}"))).unwrap();
        let rgb = image::load_from_memory(&png).unwrap().to_rgb8().get_pixel(200, 150).0;
        (rgb, r)
    };
    app.session.execute("file.new", &json!({"width": 400, "height": 300, "units": "Points"})).unwrap();
    let placed = app.session.execute("file.place", &json!({"path": pic, "at": [200, 150]})).unwrap();
    assert_eq!(placed["linked"], true, "{placed}");
    app.session.execute("document.save", &json!({"path": saved})).unwrap();
    // The file changes after the save: the reopened document holds the red preview saved for it,
    // and a PNG export reads the blue file.
    std::fs::write(&pic, one_color_png(BLUE)).unwrap();
    app.session.execute("document.open", &json!({"path": saved})).unwrap();
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 6);
    let (rgb, r) = centre(&mut app);
    assert!(near(rgb, BLUE), "ui.render draws the linked file, not its preview: {rgb:?}");
    assert_eq!(r.get("warnings"), None, "{}", r["warnings"]);

    std::fs::remove_file(&pic).unwrap();
    app.session.execute("text.create", &json!({"x": 2, "y": 290, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap();
    let overset =
        app.session.execute("text.create", &json!({"x": 300, "y": 2, "text": "Ab\nCd\nEf", "size": 6, "area": {"width": 15, "height": 8}})).unwrap();
    assert_eq!(overset["overflow"], json!([overset["id"]]), "{overset}");
    // A path whose stroke outline kept its inner lobes when it was baked.
    let baked = app.session.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 20, "height": 20})).unwrap();
    let id = vectorcraft_doc::NodeId(baked["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    doc.node_mut(id).unwrap().extras_mut().baked_stroke_lobes = true;
    let exported = app.session.execute("document.export", &json!({"format": "png", "background": "white"})).unwrap();
    let (rgb, r) = centre(&mut app);
    assert!(near(rgb, RED), "without the file ui.render draws its preview: {rgb:?}");
    assert_eq!(r["warnings"], exported["warnings"], "ui.render warns as a PNG export does: {}", r["warnings"]);
    let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(warnings.len() == 4, "{warnings:?}");
    assert!(warnings[0].contains("doesn't fit its frame"), "{warnings:?}");
    assert!(warnings[1].contains("inner lobes may be visible"), "{warnings:?}");
    assert!(warnings[2].contains("Nonexistent Sans Probe"), "{warnings:?}");
    assert!(warnings[3].contains("1 linked image output as its preview"), "{warnings:?}");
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

/// A request whose params are not an object is refused with the kind of value they are, and none of
/// their content, for the app's own commands, the engine's, and a save or an export; null params
/// stay none given.
#[test]
fn requests_refuse_params_that_are_not_an_object() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.session.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let preview = app.ui.image_trace_preview;
    for method in ["engine.execute", "ui.menu.invoke"] {
        for (id, params, got) in [("imageTrace.preview", json!("off"), "a string"), ("prefs.reset", json!(["General"]), "an array")] {
            let r = input_request(&mut app, method, json!({"command": id, "params": params}));
            let refused = format!("invalid parameters for `{id}`: the params must be an object, not {got}");
            assert_eq!((&r["ok"], &r["error"]), (&json!(false), &json!(refused)), "{method}");
        }
    }
    assert_eq!(app.ui.image_trace_preview, preview, "the preview does not toggle");
    assert_eq!(app.session.execute("prefs.get", &json!({"key": "usePreviewBounds"})).unwrap(), json!(true), "nothing is reset");
    for (method, id) in [("app.save", "document.save"), ("app.export", "document.export")] {
        let r = input_request(&mut app, method, json!([1]));
        let refused = format!("invalid parameters for `{id}`: the params must be an object, not an array");
        assert_eq!((&r["ok"], &r["error"]), (&json!(false), &json!(refused)), "{method}");
    }
    let r = input_request(&mut app, "engine.execute", json!({"command": "imageTrace.preview", "params": null}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(app.ui.image_trace_preview, !preview);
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

/// `ui.inspect` gives the measured density of the main window's display and the points an inch
/// takes at 100% while Display Print Size at 100% Zoom is on, and neither with it off (#9051).
#[test]
fn inspect_reports_the_display_density() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let ctx = egui::Context::default();
    let got = inspect(&app, &ctx);
    assert_eq!((got["screenPpi"].clone(), got["printPpi"].as_f64()), (Value::Null, Some(96.0)), "nothing measured: an inch is 96 points");
    app.set_screen_ppi(Some(127.0));
    let got = inspect(&app, &ctx);
    assert_eq!((got["screenPpi"].as_f64(), got["printPpi"].as_f64()), (Some(127.0), Some(127.0)));
    app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
    let got = inspect(&app, &ctx);
    assert_eq!((got["screenPpi"].clone(), got["printPpi"].clone()), (Value::Null, Value::Null));
}

#[test]
fn synthetic_pointer_backquote_keeps_solid_object_in_place() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let tile = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [tile], "name": "Dots", "width": 20, "height": 20})).unwrap();
    app.run("object.pattern.done", json!({})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Dots"})).unwrap();
    let solid = app.run("shape.rectangle", json!({"x": 220, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [solid], "color": "#3366cc"})).unwrap();
    app.run("select.set", json!({"ids": [id, solid]})).unwrap();
    let before = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let before_solid = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(solid)).unwrap().clone();
    let r = input_request(
        &mut app,
        "ui.pointer",
        json!({"events": [
        {"kind": "down", "x": 125, "y": 125},
        {"kind": "drag", "x": 145, "y": 125},
        {"kind": "up", "x": 145, "y": 125}
    ], "backquote": true}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let after = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
    assert_eq!(after.geometric_bounds(), before.geometric_bounds());
    assert_eq!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(solid)).unwrap(), &before_solid);
    let vectorcraft_color::Paint::Pattern { xf, .. } = after.appearance.fill_paint() else { panic!("pattern fill expected") };
    assert_eq!(xf.as_coeffs()[4], 20.0, "synthetic backquote drag changes pattern paint");
}

/// `ui.pointer` rejects a `backquote` that is not a boolean, given for the request or for any
/// event, before any of the events runs.
#[test]
fn synthetic_pointer_rejects_a_backquote_that_is_not_a_boolean() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(input_request(&mut app, "ui.tool.select", json!({"tool": "selection"}))["ok"], true);
    let before = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let down = json!({"kind": "down", "x": 125, "y": 125});
    let drag = json!({"kind": "drag", "x": 145, "y": 125});
    for params in [
        json!({"events": [down, drag, {"kind": "up", "x": 145, "y": 125}], "backquote": "true"}),
        json!({"events": [down, drag, {"kind": "up", "x": 145, "y": 125, "backquote": 1}]}),
    ] {
        let r = input_request(&mut app, "ui.pointer", params.clone());
        assert_eq!(r["ok"], false, "{params}: {r}");
        assert!(r["error"].as_str().is_some_and(|e| e.contains("`backquote` must be a boolean")), "{r}");
        assert_eq!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap(), &before, "{params}");
    }
}

/// `ui.pointer` refuses a release without coordinates and leaves the drag as it was, so a release
/// with them ends it where one sent alone would.
#[test]
fn synthetic_pointer_refuses_a_release_without_coordinates_and_keeps_the_drag() {
    let left_after_drag = |refused_release: bool| {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(input_request(&mut app, "ui.tool.select", json!({"tool": "selection"}))["ok"], true);
        let drag = json!({"events": [{"kind": "down", "x": 125, "y": 125}, {"kind": "drag", "x": 145, "y": 125}]});
        let r = input_request(&mut app, "ui.pointer", drag);
        assert_eq!(r["ok"], true, "{r}");
        if refused_release {
            let r = input_request(&mut app, "ui.pointer", json!({"events": [{"kind": "up"}]}));
            assert_eq!(r["ok"], false, "{r}");
            assert!(r["error"].as_str().is_some_and(|e| e.contains("pointer event needs numeric `x`")), "{r}");
        }
        let r = input_request(&mut app, "ui.pointer", json!({"events": [{"kind": "up", "x": 145, "y": 125}]}));
        assert_eq!(r["ok"], true, "{r}");
        app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0
    };
    let moved = left_after_drag(false);
    assert!(moved > 100.0, "the drag moves the rectangle to the right: {moved}");
    assert_eq!(left_after_drag(true), moved);
}

/// `ui.pointer` refuses an unknown event kind, a missing or malformed coordinate, a pen value or
/// `space` of the wrong type, or a screen-space event with no canvas, before any of the packet's
/// events runs.
#[test]
fn synthetic_pointer_rejects_an_unknown_kind_before_any_event_runs() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(input_request(&mut app, "ui.tool.select", json!({"tool": "selection"}))["ok"], true);
    let before = app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let moves = [json!({"kind": "down", "x": 125, "y": 125}), json!({"kind": "drag", "x": 145, "y": 125}), json!({"kind": "up", "x": 145, "y": 125})];
    for (last, error) in [
        (json!({"kind": "wiggle", "x": 145, "y": 125}), "unknown pointer kind `wiggle`"),
        (json!({"kind": "move", "y": 125}), "pointer event needs numeric `x`"),
        (json!({"kind": "move", "x": 145, "y": null}), "pointer event needs numeric `y`"),
        (json!({"kind": "move", "x": "145", "y": 125}), "pointer event needs numeric `x`"),
        (json!({"kind": "move", "x": 145, "y": 125, "space": "screen"}), "no canvas yet"),
        (json!({"kind": "move", "x": 145, "y": 125, "pressure": "bad"}), "`pressure` must be a number"),
        (json!({"kind": "move", "x": 145, "y": 125, "holdMs": "800"}), "`holdMs` must be a number"),
        (json!({"kind": "move", "x": 145, "y": 125, "tiltY": true}), "`tiltY` must be a number"),
        (json!({"kind": "move", "x": 145, "y": 125, "rotation": "90"}), "`rotation` must be a number"),
        (json!({"kind": "move", "x": 145, "y": 125, "space": "screeen"}), "`space` must be doc or screen"),
        (json!({"kind": "move", "x": 145, "y": 125, "space": true}), "`space` must be doc or screen"),
    ] {
        let events = moves.iter().cloned().chain([last]).collect::<Vec<_>>();
        let r = input_request(&mut app, "ui.pointer", json!({"events": events}));
        assert_eq!(r["ok"], false, "{error}: {r}");
        assert!(r["error"].as_str().is_some_and(|e| e.contains(error)), "{r}");
        assert_eq!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap(), &before, "{error}: the drag does not run");
    }
}

/// `ui.pointer` replies with the key object: a click on one of two selected objects makes it
/// the key, and a click on the key again lets it go.
#[test]
fn pointer_replies_name_the_key_object() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let ctx = crate::testing::ui_context();
    let click = |app: &mut VectorcraftApp| {
        let events = json!([{"kind": "down", "x": 110, "y": 20}, {"kind": "up", "x": 110, "y": 20}]);
        let (req, _) = ControlRequest::new("ui.pointer", json!({"events": events}));
        let Reply::Done(r) = handle(app, &ctx, &req) else { panic!("not done") };
        assert_eq!(r["ok"], true, "{r}");
        r["result"].get("key").cloned()
    };
    assert_eq!(click(&mut app), Some(b), "a click on a selected object makes it the key");
    assert_eq!(click(&mut app), Some(Value::Null), "a click on the key again lets it go");
}

/// One `ui.pointer` request that clicks off the selected object and then on it again ends the Color panel's picked mode,
/// as two requests do. A click on the object alone keeps the selection and the mode.
#[test]
fn a_pointer_request_that_leaves_and_restores_the_selection_ends_the_picked_color_mode() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    assert_eq!(app.run("ui.colorPanel", json!({"mode": "cmyk"})).unwrap()["shown"], "cmyk");
    let click = |at: f64| [json!({"kind": "down", "x": at, "y": at}), json!({"kind": "up", "x": at, "y": at})];
    for (events, shown) in [(click(30.0).to_vec(), "cmyk"), ([click(150.0), click(30.0)].concat(), "rgb")] {
        let r = input_request(&mut app, "ui.pointer", json!({"events": events}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(app.session.active().unwrap().selection.objects, [vectorcraft_doc::NodeId(id)]);
        assert_eq!(app.run("ui.colorPanel", json!({})).unwrap()["shown"], shown, "{events:?}");
    }
}

/// A Shape Builder click on a large selection merges on another thread: the frames go on, and
/// the `ui.pointer` reply comes once the merge is applied, with the selection after it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pointer_reply_waits_for_a_merge_on_another_thread() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Services::default()).with_control(rx);
    app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
    for k in 0..40 {
        app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
    let ctx = crate::testing::ui_context();
    let send = |app: &mut VectorcraftApp, events: Value| {
        let (req, reply) = ControlRequest::new("ui.pointer", json!({"events": events}));
        tx.send(req).unwrap();
        app.run_control(&ctx);
        reply
    };
    let hover = send(&mut app, json!([{"kind": "move", "x": 15, "y": 10}]));
    assert_eq!(hover.try_recv().unwrap()["ok"], true, "a hover is answered at once");
    app.session.tool_poll(app.view_info(), true).unwrap();
    let revision = app.session.active().unwrap().revision;
    let mut merge = vectorcraft_tools::builder::testing::pause_next_merge().unwrap();
    let click = send(&mut app, json!([{"kind": "down", "x": 15, "y": 10}, {"kind": "up", "x": 15, "y": 10}]));
    assert!(click.try_recv().is_err() && app.session.tool_editing(), "the click is not answered before the merge is applied");
    merge.wait_started().unwrap();
    // A hover sent meanwhile is answered at once; a click is made after the merge, and its
    // reply waits until then.
    let hover = send(&mut app, json!([{"kind": "move", "x": 35, "y": 10}]));
    assert_eq!(hover.try_recv().map(|r| r["ok"].clone()), Ok(json!(true)), "a hover during the merge");
    let cmd = json!({"cmd": true});
    let press = send(&mut app, json!([{"kind": "down", "x": 500, "y": 150, "mods": cmd}, {"kind": "up", "x": 500, "y": 150, "mods": cmd}]));
    assert!(press.try_recv().is_err(), "a Cmd-click during the merge waits for it");
    let hover = send(&mut app, json!([{"kind": "move", "x": 45, "y": 10}]));
    assert_eq!(hover.try_recv().map(|r| r["ok"].clone()), Ok(json!(true)), "a hover after the held Cmd-click");
    assert!(app.session.tool_editing(), "the merge is being computed until the reply goes");
    assert_eq!(app.session.active().unwrap().revision, revision);
    merge.release();
    let r = app.session.tool_poll(app.view_info(), true);
    crate::canvas::apply_requests(&mut app, r);
    app.run_control(&ctx);
    let reply = click.try_recv().expect("the merge was applied before answering the click");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["selection"].as_array().map(Vec::len), Some(41), "{reply}: the selection after the merge");
    assert_ne!(app.session.active().unwrap().revision, revision);
    let r = app.session.tool_poll(app.view_info(), true);
    crate::canvas::apply_requests(&mut app, r);
    app.run_control(&ctx);
    let press = press.try_recv().expect("the held Cmd-click was applied after the merge");
    assert_eq!(press["result"]["selection"].as_array().map(Vec::len), Some(0), "{press}: the lent selection tool deselected after the merge");
    assert_eq!(press["result"]["tool"], "shapeBuilder", "{press}");
}

/// A Cmd-click held while a Shape Builder merge is computed on another thread makes the artboard
/// it lands in active once it is made, as a Cmd-click made at once does: by the frames' checks,
/// by choosing another tool first, or before a command that acts on the active artboard takes
/// it.
#[test]
fn a_held_cmd_click_makes_its_artboard_active() {
    for then in ["frames", "another tool", "All on Active Artboard", "another document"] {
        held_cmd_click(then);
    }
}

fn held_cmd_click(then: &str) {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    if then == "another document" {
        // A document with an artboard where the press is, whose view keeps its own.
        app.run("file.new", json!({"width": 1400, "height": 200})).unwrap();
        app.run("artboard.new", json!({"x": 1000, "y": 0, "width": 300, "height": 200})).unwrap();
        app.view_mut().unwrap().artboard = 0;
    }
    app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
    app.run("artboard.new", json!({"x": 1000, "y": 0, "width": 300, "height": 200})).unwrap();
    for k in 0..40 {
        app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
    app.view_mut().unwrap().artboard = 0;
    let view = app.view_info();
    let at = |kind, x, mods| PointerEvent { kind, pos: craft_geom::Point::new(x, 10.0), mods, pressure: 1.0, backquote: false, pen: None };
    crate::canvas::dispatch(&mut app, &at(PointerKind::Move, 15.0, Mods::default()), view);
    app.session.tool_poll(view, true).unwrap();
    crate::canvas::dispatch(&mut app, &at(PointerKind::Down, 15.0, Mods::default()), view);
    crate::canvas::dispatch(&mut app, &at(PointerKind::Up, 15.0, Mods::default()), view);
    let cmd = Mods { cmd: true, ..Default::default() };
    crate::canvas::dispatch(&mut app, &at(PointerKind::Down, 1100.0, cmd), view);
    crate::canvas::dispatch(&mut app, &at(PointerKind::Up, 1100.0, cmd), view);
    assert_eq!(app.view().unwrap().artboard, 0, "{then}: the Cmd-click is held");
    if then == "another tool" {
        app.select_tool("rectangle");
        assert!(!app.session.tool_editing(), "{then}");
    }
    if then == "All on Active Artboard" {
        app.run("select.allOnArtboard", json!({})).unwrap();
        assert!(app.session.doc().unwrap().selection.is_empty(), "{then}: the second artboard, which holds no art");
    }
    let doc = app.session.active_index().unwrap();
    if then == "another document" {
        // A document tab chosen.
        app.session.set_active(0);
    }
    while app.session.tool_waiting() {
        let r = app.session.tool_poll(view, true);
        crate::canvas::apply_requests(&mut app, r);
    }
    app.sync_views();
    assert_eq!(app.views[doc].artboard, 1, "{then}: the Cmd-click made the artboard it landed in active");
    if then == "another document" {
        assert_eq!(app.views[0].artboard, 0, "{then}: the other document's view keeps its artboard");
    }
}

fn start_shape_builder_merge(app: &mut VectorcraftApp) {
    app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
    for k in 0..40 {
        app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
    let view = app.view_info();
    let at = |kind| PointerEvent { kind, pos: craft_geom::Point::new(15.0, 10.0), mods: Mods::default(), pressure: 1.0, backquote: false, pen: None };
    crate::canvas::dispatch(app, &at(PointerKind::Move), view);
    app.session.tool_poll(view, true).unwrap();
    crate::canvas::dispatch(app, &at(PointerKind::Down), view);
    crate::canvas::dispatch(app, &at(PointerKind::Up), view);
}

/// A dialog chosen from the menu, or with `ui.menuDialog`, while a Shape Builder merge is
/// computed on another thread opens after the merge is applied, on the merged art. So do the
/// app's own dialogs (Recolor Artwork), from the menu or a panel's button.
#[test]
fn menu_dialogs_open_after_a_merge_on_another_thread() {
    for route in ["menu", "ui.menuDialog", "app dialog from the menu", "app dialog from a panel"] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
        start_shape_builder_merge(&mut app);
        assert!(app.session.tool_editing(), "{route}");
        match route {
            "menu" => crate::menus::invoke(&mut app, "object.move", json!({})),
            "ui.menuDialog" => {
                app.run("ui.menuDialog", json!({"command": "object.move"})).unwrap();
            }
            "app dialog from the menu" => crate::menus::invoke(&mut app, "ui.recolorDialog", json!({})),
            _ => {
                app.run("ui.recolorDialog", json!({})).unwrap();
            }
        }
        assert!(dialog_open(&app), "{route}: the dialog is open");
        assert!(!app.session.tool_editing(), "{route}");
        let merged = app.session.doc().unwrap().history.undo.last().map(|e| e.label.clone());
        assert_eq!(merged.as_deref(), Some("Shape Builder"), "{route}");
        assert_eq!(app.session.doc().unwrap().selection.objects.len(), 41, "{route}: the dialog acts on the merged art");
    }
}

/// The Separations panel's checkboxes and a preference set while a Shape Builder merge is
/// computed on another thread apply the merge first, and the document keeps it. The checkboxes
/// leave the view off, so they apply it by command id without giving the documents new revisions.
#[test]
fn panels_that_redraw_apply_a_merge_on_another_thread_first() {
    // The proof view the checkboxes leave off is the whole process's.
    let _view = crate::testing::DefaultProofView::new();
    let cases = [
        ("view.separationsPreview", json!({"on": false})),
        ("view.overprintPreview", json!({"on": false})),
        ("prefs.set", json!({"values": {"gridlineEvery": 90}})),
    ];
    for (id, params) in cases {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
        for k in 0..40 {
            app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
        let view = app.view_info();
        let at =
            |kind| PointerEvent { kind, pos: craft_geom::Point::new(15.0, 10.0), mods: Mods::default(), pressure: 1.0, backquote: false, pen: None };
        crate::canvas::dispatch(&mut app, &at(PointerKind::Move), view);
        app.session.tool_poll(view, true).unwrap();
        crate::canvas::dispatch(&mut app, &at(PointerKind::Down), view);
        crate::canvas::dispatch(&mut app, &at(PointerKind::Up), view);
        assert!(app.session.tool_editing(), "{id}");
        app.run(id, params).unwrap();
        assert!(!app.session.tool_editing(), "{id}");
        for _ in 0..3 {
            app.session.tool_poll(view, false).unwrap();
        }
        let merged = app.session.doc().unwrap().history.undo.last().map(|e| e.label.clone());
        assert_eq!(merged.as_deref(), Some("Shape Builder"), "{id}");
        assert_eq!(app.session.doc().unwrap().selection.objects.len(), 41, "{id}");
    }
}

/// Saving, exporting or closing while a Shape Builder merge is computed on another thread
/// applies the merge first: the file holds it, and closing asks to save it.
#[test]
fn save_and_close_apply_a_merge_on_another_thread_first() {
    let dir = crate::tests_folder::Folder::adopt(vectorcraft_testkit::temp_dir("control-merge-save"));
    for then in ["file.saveAs", "file.exportAs", "file.close"] {
        let services = Services { write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))), ..Default::default() };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
        app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
        for k in 0..40 {
            app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
        // As if just saved: only the merge modifies it.
        app.session.doc_mut().unwrap().mark_saved();
        let view = app.view_info();
        let at =
            |kind| PointerEvent { kind, pos: craft_geom::Point::new(15.0, 10.0), mods: Mods::default(), pressure: 1.0, backquote: false, pen: None };
        crate::canvas::dispatch(&mut app, &at(PointerKind::Move), view);
        app.session.tool_poll(view, true).unwrap();
        crate::canvas::dispatch(&mut app, &at(PointerKind::Down), view);
        crate::canvas::dispatch(&mut app, &at(PointerKind::Up), view);
        assert!(app.session.tool_editing() && !app.session.doc().unwrap().is_dirty(), "{then}");
        let path = dir.join(if then == "file.exportAs" { "a.svg" } else { "a.vectorcraft" });
        let p = if then == "file.close" { json!({}) } else { json!({"path": path.to_string_lossy()}) };
        let r = app.run(then, p).unwrap();
        assert!(!app.session.tool_editing(), "{then}");
        let merged = app.session.doc().unwrap().history.undo.last().map(|e| e.label.clone());
        assert_eq!(merged.as_deref(), Some("Shape Builder"), "{then}");
        match then {
            "file.saveAs" => assert!(!app.session.doc().unwrap().is_dirty(), "the file holds the merge"),
            "file.exportAs" => assert!(app.session.doc().unwrap().is_dirty(), "an export leaves the document modified"),
            _ => assert_eq!(r["pending"], "saveChanges", "closing asks to save the merge"),
        }
    }
}

#[test]
fn engine_commands_filters_the_ui_catalogue_without_changing_the_default() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let call = |app: &mut VectorcraftApp, options| input_request(app, "engine.commands", options)["result"].clone();
    let full = call(&mut app, json!({}));
    assert_eq!(full, super::all_commands(&app));
    assert_eq!(call(&mut app, Value::Null), full);
    assert!(full.as_array().unwrap().iter().any(|row| row["inputSchema"].is_object()));

    let filtered = call(&mut app, json!({"filter": "TOOL.SELECTLASTSELECTION", "brief": true}));
    let rows = filtered.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], "tool.selectLastSelection");
    assert_eq!(rows[0]["ui"], true);
    assert!(rows[0].get("params").is_none());
    assert_eq!(call(&mut app, json!({"filter": "vc-11818-no-such-command"})), json!([]));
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

/// One host frame of `app` on `ctx` with `raw`: the input the host hands before the frame, then the
/// UI passes. `pass` runs at the start of each pass.
fn host_frame(app: &mut VectorcraftApp, ctx: &egui::Context, mut raw: egui::RawInput, mut pass: impl FnMut(&egui::Context)) {
    app.adopt_context(ctx);
    app.raw_input(ctx, &mut raw);
    craft::ui::shell::embed::before_input(ctx, |out| app.frame_input(out));
    let mut out = ctx.run_ui(raw, |ui| {
        pass(ui.ctx());
        app.tick(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
}

/// The input the host hands before the next frame, which publishes the passes of the frame before.
fn next_input(app: &mut VectorcraftApp, ctx: &egui::Context) {
    craft::ui::shell::embed::before_input(ctx, |out| app.frame_input(out));
}

/// A frame with a key records one sample of the work before its UI pass (`perf.inputRuns`), which
/// `frameMs` leaves out. After a key that runs no command (F13 has no shortcut), the next frame's input
/// reports a frame of one pass with no discards. After a key whose command runs in its frame (A chooses
/// the Direct Selection tool), it reports the pass egui ran again to show it, with its reason.
#[test]
fn a_frame_with_a_key_records_one_input_span() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    host_frame(&mut app, &ctx, egui::RawInput::default(), |_| {});
    let before = input_request(&mut app, "ui.inspect", json!({}))["result"]["perf"].clone();
    let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let raw = egui::RawInput { events: vec![key(egui::Key::F13, true), key(egui::Key::F13, false)], ..Default::default() };
    host_frame(&mut app, &ctx, raw, |_| {});
    let perf = input_request(&mut app, "ui.inspect", json!({}))["result"]["perf"].clone();
    let runs = |perf: &Value| perf["inputRuns"].as_u64().unwrap_or_else(|| panic!("inputRuns is a count: {perf}"));
    assert_eq!(runs(&perf), runs(&before) + 1, "{before} then {perf}");
    next_input(&mut app, &ctx);
    let perf = input_request(&mut app, "ui.inspect", json!({}))["result"]["perf"].clone();
    assert_eq!(perf["passes"], 1, "{perf}");
    assert_eq!(perf["discardReasons"], json!([]), "{perf}");
    assert_eq!(perf["accesskit"], true, "the test window has the access tree on: {perf}");
    for key in ["frameMs", "inputMs", "dockMs", "canvasMs", "passesMs"] {
        assert!(perf[key].is_number(), "{key}: {perf}");
    }
    let before = perf;
    let raw = egui::RawInput { events: vec![key(egui::Key::A, true), key(egui::Key::A, false)], ..Default::default() };
    host_frame(&mut app, &ctx, raw, |_| {});
    assert_eq!(app.session.tool_id(), "directSelection", "A chose the Direct Selection tool in its frame");
    let perf = input_request(&mut app, "ui.inspect", json!({}))["result"]["perf"].clone();
    assert_eq!(runs(&perf), runs(&before) + 1, "one sample for the frame, not one per pass: {before} then {perf}");
    next_input(&mut app, &ctx);
    let perf = input_request(&mut app, "ui.inspect", json!({}))["result"]["perf"].clone();
    assert_eq!(perf["passes"], 2, "{perf}");
    let reasons = perf["discardReasons"].as_array().unwrap_or_else(|| panic!("discardReasons is a list: {perf}"));
    assert!(reasons.len() == 1 && reasons[0].as_str().is_some_and(|r| r.ends_with(" app commands ran")), "{perf}");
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
