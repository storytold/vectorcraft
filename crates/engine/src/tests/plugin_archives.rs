//! Plug-ins installed from a `.zip` archive (#13034): `plugin.install` and `plugin.inspect` read a `.wasm` or
//! `.vcplugin` entry of an archive while the Look Inside .zip Archives preference is on, and refuse the archive
//! while it is off.

use serde_json::{Value, json};
use vectorcraft_plugins::{registry, wat as tpl};

use crate::cmd::plugin::{ARCHIVES_OFF, archive_plugins};
use crate::*;

/// A filter plug-in module with id `id`.
fn module(id: &str) -> Vec<u8> {
    wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), r#"{"objects":[]}"#)).unwrap()
}

/// A `.zip` archive of `entries`, each stored.
fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = craft_zip::Writer::new();
    for (name, bytes) in entries {
        zip.add(name, bytes, craft_zip::Compression::Stored).unwrap();
    }
    zip.finish().unwrap()
}

/// Writes `bytes` to a file of this test process named `name` → its path.
fn file(name: &str, bytes: &[u8]) -> String {
    let path = std::env::temp_dir().join(format!("vc-plugin-zip-{}-{name}", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    path.display().to_string()
}

/// A session with the Look Inside .zip Archives preference set to `on`.
fn session(on: bool) -> Session {
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "pluginZipArchives", "value": on})).unwrap();
    s
}

fn error(s: &mut Session, cmd: &str, p: Value) -> String {
    match s.execute(cmd, &p) {
        Ok(v) => panic!("{cmd} {p}: {v}"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn a_zip_is_refused_while_the_preference_is_off_and_its_plugin_installs_once_it_is_on() {
    let id = "test.engine.zip.single";
    let wasm = module(id);
    let path = file("single.zip", &zip(&[("readme.txt", b"notes"), ("single.wasm", &wasm)]));
    let mut off = session(false);
    for cmd in ["plugin.inspect", "plugin.install"] {
        let e = error(&mut off, cmd, json!({ "path": path }));
        assert!(e.contains(ARCHIVES_OFF), "{cmd}: {e}");
    }
    assert!(registry::get(id).is_none(), "nothing installed while the preference is off");
    let mut on = session(true);
    let inspected = on.execute("plugin.inspect", &json!({ "path": path })).unwrap();
    assert_eq!(inspected["id"], id);
    assert!(registry::get(id).is_none(), "inspect installs nothing");
    let installed = on.execute("plugin.install", &json!({ "path": path })).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(installed["hash"], vectorcraft_plugins::permissions::sha256_hex(&wasm), "the entry's bytes are the module");
    assert!(installed["source"].as_str().is_some_and(|s| s.ends_with("single.wasm")), "{installed}");
    assert!(registry::get(id).is_some());
    registry::remove(id);
}

/// AppleDouble metadata does not count as another plug-in alongside a real entry.
#[test]
fn apple_double_metadata_is_not_listed_as_a_plugin() {
    let path = file(
        "apple-double.zip",
        &zip(&[
            ("filter.wasm", b"module"),
            ("__MACOSX/._filter.wasm", b"metadata"),
            ("pkg/__MACOSX/filter.wasm", b"metadata"),
            ("pkg/._filter.vcplugin", b"metadata"),
        ]),
    );
    let (entries, _) = archive_plugins(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(entries, ["filter.wasm"]);
}

/// Entries with the same decoded name are refused even when neither is a plug-in.
#[test]
fn duplicate_decoded_entry_names_are_refused() {
    let mut bytes = zip(&[("é.txt", b"first"), ("x.txt", b"second"), ("filter.wasm", b"module")]);
    // Give the second entry the CP437 spelling of `é.txt` in both headers.
    for (signature, name_offset, flags_offset) in [(b"PK\x03\x04", 30, 6), (b"PK\x01\x02", 46, 8)] {
        let at = (name_offset..bytes.len())
            .find(|&i| bytes[i..].starts_with(b"x.txt") && bytes[i - name_offset..].starts_with(signature))
            .expect("a header for x.txt");
        bytes[at] = 0x82;
        bytes[at - name_offset + flags_offset + 1] &= !0x08;
    }
    let path = file("duplicate-decoded.zip", &bytes);
    let listed = archive_plugins(&path);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(listed.unwrap_err(), "the .zip archive holds two entries with one name");
}

#[test]
fn an_archive_with_several_plugins_installs_only_the_entry_named() {
    let (a, b) = ("test.engine.zip.a", "test.engine.zip.b");
    let path = file("several.zip", &zip(&[("a.wasm", &module(a)), ("notes.txt", b"x"), ("sub/b.wasm", &module(b))]));
    let mut s = session(true);
    let (entries, hash) = archive_plugins(&path).unwrap();
    assert_eq!(entries, ["a.wasm", "sub/b.wasm"], "plug-in entries in the archive's order");
    let e = error(&mut s, "plugin.install", json!({ "path": path, "entry": "a.wasm", "archiveHash": "0".repeat(64) }));
    assert!(e.contains("`archiveHash`"), "{e}");
    assert!(registry::get(a).is_none(), "an archive with other bytes installs nothing");
    let e = error(&mut s, "plugin.install", json!({ "path": path }));
    assert!(e.contains("several plug-ins") && e.contains("a.wasm, sub/b.wasm") && !e.contains("notes.txt"), "{e}");
    let e = error(&mut s, "plugin.install", json!({ "path": path, "entry": "notes.txt" }));
    assert!(e.contains("no .wasm or .vcplugin entry"), "{e}");
    assert!(error(&mut s, "plugin.install", json!({ "path": path, "entry": 3 })).contains("`entry` must be"));
    s.execute("plugin.install", &json!({ "path": path, "entry": "sub/b.wasm", "archiveHash": hash })).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(registry::get(b).is_some() && registry::get(a).is_none(), "only the entry named is installed");
    registry::remove(b);
}

/// An `entry` the archive doesn't hold is named in the error with its hidden characters escaped.
#[test]
fn a_missing_entry_name_is_escaped_in_the_error() {
    let path = file("missing.zip", &zip(&[("present.wasm", b"")]));
    let e = error(&mut session(true), "plugin.inspect", json!({ "path": path, "entry": "miss\u{202E}ing.wasm" }));
    std::fs::remove_file(&path).unwrap();
    assert!(e.contains(r"no .wasm or .vcplugin entry miss\u{202E}ing.wasm") && !e.contains('\u{202E}'), "{e}");
}

/// The missing-entry error counts the plug-ins and shows only the first eight names, escaped and capped.
#[test]
fn the_missing_entry_error_shows_a_bounded_list_of_names() {
    let bidi = "plug\u{202E}in.wasm";
    let long = format!("{}hidden-tail.wasm", "x".repeat(vectorcraft_plugins::permissions::MAX_SHOWN_FIELD));
    let mut names = vec![bidi.to_string(), long];
    names.extend((3..=10).map(|i| format!("choice-{i}.wasm")));
    let entries: Vec<(&str, &[u8])> = names.iter().map(|name| (name.as_str(), &b""[..])).collect();
    let path = file("many.zip", &zip(&entries));
    let e = error(&mut session(true), "plugin.install", json!({ "path": path }));
    std::fs::remove_file(&path).unwrap();
    assert!(e.contains("several plug-ins: give `entry` (10 total)"), "{e}");
    assert!(e.contains(r"plug\u{202E}in.wasm") && !e.contains(bidi) && !e.contains("hidden-tail.wasm"), "{e}");
    assert!(e.contains("choice-8.wasm and 2 more") && !e.contains("choice-9.wasm") && !e.contains("choice-10.wasm"), "{e}");
}

#[test]
fn entry_is_refused_without_a_zip_path() {
    let mut s = session(true);
    let data = vectorcraft_format::base64_encode(&module("test.engine.zip.data"));
    let wasm = file("plain.wasm", &module("test.engine.zip.plain"));
    for p in [json!({ "dataBase64": data, "entry": "a.wasm" }), json!({ "path": wasm, "entry": "a.wasm" })] {
        assert!(error(&mut s, "plugin.install", p).contains("`entry` and `archiveHash` name a plug-in in the .zip archive"));
    }
    std::fs::remove_file(&wasm).unwrap();
    assert!(registry::get("test.engine.zip.data").is_none() && registry::get("test.engine.zip.plain").is_none());
}

/// A `.vcplugin` entry's script is read from the manifest's own folder in the archive: a `.js` entry of the same
/// name elsewhere, which is not UTF-8 text and would fail the install, is not read.
#[test]
fn a_javascript_plugin_reads_its_script_beside_its_manifest_in_the_archive() {
    let id = "test.engine.zip.js";
    let manifest = json!({"id": id, "name": "Zipped JS", "kind": "filter", "runtime": "js", "script": "run.js"}).to_string();
    let entries: [(&str, &[u8]); 3] =
        [("run.js", &[0xff, 0xfe]), ("pkg/zipped.vcplugin", manifest.as_bytes()), ("pkg/run.js", b"function run(input) { return input; }")];
    let path = file("js.zip", &zip(&entries));
    session(true).execute("plugin.install", &json!({ "path": path })).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(registry::get(id).and_then(|p| p.script().map(str::to_string)).as_deref(), Some("run.js"));
    registry::remove(id);
}

/// Gives entry `name` of the archive `bytes` the Unix mode `mode` in its central directory record.
fn with_unix_mode(mut bytes: Vec<u8>, name: &str, mode: u32) -> Vec<u8> {
    let at = (46..bytes.len())
        .find(|&i| bytes[i..].starts_with(name.as_bytes()) && bytes[i - 46..].starts_with(&[0x50, 0x4b, 0x01, 0x02]))
        .expect("a central directory record for the entry")
        - 46;
    // Made by Unix, with the mode in the high half of the external attributes.
    bytes[at + 5] = 3;
    bytes[at + 38..at + 42].copy_from_slice(&(mode << 16).to_le_bytes());
    bytes
}

/// The Unix modes of a symbolic link, a named pipe, a character device, a block device and a socket.
const SPECIAL_MODES: [u32; 5] = [0o120_777, 0o010_644, 0o020_644, 0o060_644, 0o140_644];

/// A `.vcplugin` entry whose script is a link, pipe, device or socket entry is refused: the entry's bytes are not
/// read as the script.
#[test]
fn a_javascript_plugin_whose_script_entry_is_not_a_regular_file_is_refused() {
    let id = "test.engine.zip.jslink";
    let manifest = json!({"id": id, "name": "Linked JS", "kind": "filter", "runtime": "js", "script": "run.js"}).to_string();
    let plain = zip(&[("linked.vcplugin", manifest.as_bytes()), ("run.js", b"function run(i) { return i; }")]);
    let mut s = session(true);
    for mode in SPECIAL_MODES {
        let path = file("jslink.zip", &with_unix_mode(plain.clone(), "run.js", mode));
        let e = error(&mut s, "plugin.install", json!({ "path": path }));
        std::fs::remove_file(&path).unwrap();
        assert!(e.contains("run.js is not a regular file"), "{mode:o}: {e}");
    }
    assert!(registry::get(id).is_none());
}

/// An archive with a link, pipe, device or socket entry named as a plug-in is refused, and an entry with the mode of
/// a regular file, or a Unix entry without a file type, is listed.
#[test]
fn a_plugin_entry_that_is_not_a_regular_file_is_refused() {
    let plain = zip(&[("notes.txt", b"x"), ("filter.wasm", b"module")]);
    let listed = |mode: u32| {
        let path = file("mode.zip", &with_unix_mode(plain.clone(), "filter.wasm", mode));
        let listed = archive_plugins(&path);
        std::fs::remove_file(&path).unwrap();
        listed.map(|(entries, _)| entries)
    };
    for mode in SPECIAL_MODES {
        assert_eq!(listed(mode).unwrap_err(), "the .zip archive's entry filter.wasm is not a regular file", "{mode:o}");
    }
    for mode in [0o100_644, 0o644] {
        assert_eq!(listed(mode).unwrap(), ["filter.wasm"], "{mode:o}");
    }
}

/// A named-pipe entry is refused when its name is UTF-8 without the flag that says so, which ZIP readers decode in
/// different ways.
#[test]
fn a_named_pipe_entry_with_an_unflagged_name_is_refused() {
    let name = "é.wasm";
    let mut bytes = with_unix_mode(zip(&[("notes.txt", b"x"), (name, b"module")]), name, 0o010_644);
    for (signature, name_offset, flags_offset) in [(b"PK\x03\x04", 30, 6), (b"PK\x01\x02", 46, 8)] {
        let at = (name_offset..bytes.len())
            .find(|&i| bytes[i..].starts_with(name.as_bytes()) && bytes[i - name_offset..].starts_with(signature))
            .expect("a header for the entry");
        bytes[at - name_offset + flags_offset + 1] &= !0x08;
    }
    let path = file("unflagged.zip", &bytes);
    let listed = archive_plugins(&path);
    std::fs::remove_file(&path).unwrap();
    assert!(listed.as_ref().is_err_and(|e| e.contains("is not a regular file")), "{listed:?}");
}

/// An entry whose name climbs out of the archive is not offered as a plug-in, so an archive whose only plug-in entry
/// is `../evil.wasm` holds none, and next to another plug-in it does not count as a second one.
#[test]
fn entries_that_leave_the_archive_are_not_plugins() {
    let (good, evil) = ("test.engine.zip.good", "test.engine.zip.evil");
    // The writer refuses `..`, so the archive is written with `xx/` and patched to `../` in both headers.
    let patch = |bytes: Vec<u8>| -> Vec<u8> {
        let mut bytes = bytes;
        let needle = b"xx/evil.wasm";
        let at: Vec<usize> = bytes.windows(needle.len()).enumerate().filter(|(_, w)| w == needle).map(|(i, _)| i).collect();
        assert_eq!(at.len(), 2, "the local header and the central directory name the entry");
        for i in at {
            bytes[i..i + needle.len()].copy_from_slice(b"../evil.wasm");
        }
        bytes
    };
    let alone = file("evil.zip", &patch(zip(&[("xx/evil.wasm", &module(evil))])));
    let mut s = session(true);
    assert!(archive_plugins(&alone).unwrap().0.is_empty());
    assert!(error(&mut s, "plugin.install", json!({ "path": alone })).contains("holds no .wasm or .vcplugin plug-in"));
    assert!(error(&mut s, "plugin.install", json!({ "path": alone, "entry": "../evil.wasm" })).contains("no .wasm or .vcplugin entry"));
    let beside = file("beside.zip", &patch(zip(&[("xx/evil.wasm", &module(evil)), ("good.wasm", &module(good))])));
    s.execute("plugin.install", &json!({ "path": beside })).unwrap();
    std::fs::remove_file(&alone).unwrap();
    std::fs::remove_file(&beside).unwrap();
    assert!(registry::get(good).is_some() && registry::get(evil).is_none());
    registry::remove(good);
}

/// A backslash in an entry name keeps it out of the list and prevents loading it by name.
#[test]
fn entries_with_backslashes_are_not_plugins() {
    let name = r"pkg\filter.vcplugin";
    let path = file("backslash.zip", &zip(&[(name, b"manifest"), ("pkg/filter.wasm", b"module")]));
    let (entries, _) = archive_plugins(&path).unwrap();
    let e = error(&mut session(true), "plugin.inspect", json!({ "path": path, "entry": name }));
    std::fs::remove_file(&path).unwrap();
    assert_eq!(entries, ["pkg/filter.wasm"]);
    assert!(e.contains("no .wasm or .vcplugin entry"), "{e}");
}

/// An archive whose comment is a second archive has two end records, and ZIP readers differ in which one they use. The
/// file type that is checked and the bytes that are read come from the same one: here the first archive's entry, a
/// regular file, and not the second archive's entry of that name, a named pipe.
#[test]
fn an_archive_with_two_end_records_is_checked_and_read_through_one_of_them() {
    let (checked, hidden) = ("test.engine.zip.checked", "test.engine.zip.hidden");
    let mut bytes = zip(&[("filter.wasm", &module(checked))]);
    let second = with_unix_mode(zip(&[("filter.wasm", &module(hidden))]), "filter.wasm", 0o010_644);
    let comment_len = bytes.len() - 2;
    bytes[comment_len..].copy_from_slice(&u16::try_from(second.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(&second);
    let path = file("two-directories.zip", &bytes);
    let listed = archive_plugins(&path);
    let inspected = session(true).execute("plugin.inspect", &json!({ "path": path }));
    std::fs::remove_file(&path).unwrap();
    assert_eq!(listed.unwrap().0, ["filter.wasm"]);
    assert_eq!(inspected.unwrap()["id"], checked, "the module of the entry whose file type was checked");
}

/// An archive that declares more or fewer entries than its directory holds is refused.
#[test]
fn an_archive_whose_entry_count_does_not_match_its_directory_is_refused() {
    let whole = zip(&[("a.wasm", b"first"), ("b.wasm", b"second")]);
    let mut more = whole.clone();
    let second = (0..whole.len()).rev().find(|&i| whole[i..].starts_with(&[0x50, 0x4b, 0x01, 0x02])).expect("the second entry's record");
    more[second] = 0;
    let mut fewer = whole;
    // The end record holds the count twice: the entries on its disk and in all.
    let end = fewer.len() - 22;
    fewer[end + 8..end + 12].copy_from_slice(&[1, 0, 1, 0]);
    for (what, bytes) in [("more", more), ("fewer", fewer)] {
        let path = file("entry-count.zip", &bytes);
        let listed = archive_plugins(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(listed.unwrap_err(), "the .zip archive's list of entries is damaged", "{what}");
    }
}

/// Two entries stored under one name are refused when an extra field of the second gives it another name.
#[test]
fn entries_stored_under_one_name_are_refused_when_an_extra_field_renames_one() {
    let mut bytes = zip(&[("a.txt", b"first"), ("b.txt", b"second"), ("filter.wasm", b"module")]);
    let names: Vec<usize> = (0..bytes.len()).filter(|&i| bytes[i..].starts_with(b"b.txt")).collect();
    let [local, central] = names[..] else { panic!("the local header and the central directory name the entry: {names:?}") };
    bytes[local] = b'a';
    bytes[central] = b'a';
    // A Unicode Path field: its version, the CRC-32 of the stored name, and the name to use.
    let mut extra = vec![0x75, 0x70, 10, 0, 1];
    extra.extend_from_slice(&craft_zip::lenient::crc32(b"a.txt").to_le_bytes());
    extra.extend_from_slice(b"b.txt");
    let record = central - 46;
    // The field counts only for a name without the UTF-8 flag.
    bytes[local - 30 + 7] &= !0x08;
    bytes[record + 9] &= !0x08;
    assert_eq!(bytes[record + 30..record + 32], [0, 0], "the record has no extra field yet");
    bytes[record + 30] = u8::try_from(extra.len()).unwrap();
    let size = bytes.len() - 22 + 12;
    let directory = u32::from_le_bytes(bytes[size..size + 4].try_into().unwrap()) + u32::try_from(extra.len()).unwrap();
    bytes[size..size + 4].copy_from_slice(&directory.to_le_bytes());
    bytes.splice(central + 5..central + 5, extra);
    let path = file("renamed.zip", &bytes);
    let listed = archive_plugins(&path);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(listed.unwrap_err(), "the .zip archive holds two entries with one name");
}

/// A `.zip` path that names a named pipe is refused before it is read, without waiting for a writer.
#[cfg(unix)]
#[test]
fn a_named_pipe_at_a_zip_path_is_refused_without_waiting() {
    let path = std::env::temp_dir().join(format!("vc-plugin-zip-{}-pipe.zip", std::process::id()));
    let _ = std::fs::remove_file(&path);
    assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
    let path = path.display().to_string();
    let listed = archive_plugins(&path);
    let e = error(&mut session(true), "plugin.install", json!({ "path": path }));
    std::fs::remove_file(&path).unwrap();
    assert!(listed.is_err_and(|e| e.contains("is not a file")), "the listing refuses it too");
    assert!(e.contains("is not a file"), "{e}");
}

#[test]
fn an_archive_declaring_more_entries_than_the_limit_is_refused() {
    let id = "test.engine.zip.crowded";
    let wasm = module(id);
    let mut names: Vec<String> = (0..4096).map(|i| format!("f{i}.txt")).collect();
    names.push("crowded.wasm".into());
    let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), if n.ends_with(".wasm") { &wasm[..] } else { &b""[..] })).collect();
    let path = file("crowded.zip", &zip(&entries));
    let r = session(true).execute("plugin.install", &json!({ "path": path }));
    std::fs::remove_file(&path).unwrap();
    assert!(r.is_err(), "{r:?}");
    assert!(registry::get(id).is_none());
}
