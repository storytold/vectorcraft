//! `XMPFile` in a script: reading and writing a sidecar packet through the script's file places,
//! scanning another file for its packet, and the paths and packets it refuses.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::*;

include!("support/script_xmp.rs");

/// A sidecar whose write fails is left as it was and is not named in `written`.
#[test]
fn a_failed_write_is_not_listed_as_written() {
    let base = folder("unwritten");
    let mut s = with_data(&base);
    logged(&mut s, &base, &format!("var f = new File(Folder.userData.fsName + '/u.xmp'); f.open('w'); f.write({PACKET:?}); f.close();"));
    crate::script::files::XMP_WRITE_FAILS.with(|f| f.set(true));
    let r = run_in(
        &mut s,
        &base,
        "var x = new XMPFile(Folder.userData.fsName + '/u.xmp', XMPConst.FILE_UNKNOWN, XMPConst.OPEN_FOR_UPDATE);\n\
         var m = x.getXMP(); m.setProperty(XMPConst.NS_DC, 'format', 'changed'); x.putXMP(m);\n\
         try { x.closeFile(); } catch (e) { vc.log(e.message); }",
    );
    crate::script::files::XMP_WRITE_FAILS.with(|f| f.set(false));
    let r = r.unwrap();
    assert_eq!(r["log"], json!(["Script file could not be written"]));
    assert_eq!(r["written"], json!([]), "a file the run did not change is not listed");
    let _ = std::fs::remove_dir_all(base);
}

/// The file named `name` in `dir` or a folder inside it.
fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()) {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, name) {
                return Some(found);
            }
        } else if entry.file_name() == name {
            return Some(path);
        }
    }
    None
}

/// A write that fails leaves the sidecar as it was and the `XMPFile` open with its packet, so a
/// later `closeFile` of the same object writes it.
#[test]
fn a_failed_write_keeps_the_packet_for_a_later_close() {
    let base = folder("fails");
    let mut s = with_data(&base);
    crate::script::files::XMP_WRITE_FAILS.with(|f| f.set(true));
    start_framed(
        &mut s,
        &base,
        &format!(
            "var p = Folder.userData.fsName + '/k.xmp'; var f = new File(p); f.open('w'); f.write({PACKET:?}); f.close();\n\
             var kept = new XMPFile(p, XMPConst.FILE_UNKNOWN, XMPConst.OPEN_FOR_UPDATE);\n\
             var m = kept.getXMP(); m.setProperty(XMPConst.NS_DC, 'format', 'changed'); kept.putXMP(m);\n\
             var out = []; try {{ kept.closeFile(); out.push('closed'); }} catch (e) {{ out.push(e.message, kept.getXMP().getProperty(XMPConst.NS_DC, 'format').value); }}\n\
             File.saveDialog('pause'); kept.closeFile(); out.push('closed'); vc.log(out); vc.log(p);"
        ),
    );
    let paused = pump_to_picker(&mut s);
    crate::script::files::XMP_WRITE_FAILS.with(|f| f.set(false));
    assert!(paused.is_none(), "the run waits at the dialog: {paused:?}");
    let path = find_file(&base.join("settings"), "k.xmp").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), PACKET, "the failed write leaves the file as it was");
    assert!(s.script_pick(crate::script::files::PickAnswer::Deny));
    let r = pump_to_picker(&mut s).unwrap().unwrap();
    assert_eq!(r["log"][0], json!(["Script file could not be written", "changed", "closed"]));
    assert!(std::fs::read_to_string(&path).unwrap().contains("<dc:format>changed</dc:format>"), "the same XMPFile writes on its next close");
    let _ = std::fs::remove_dir_all(base);
}

#[cfg(unix)]
#[test]
fn a_directory_flush_failure_keeps_the_written_packet_and_allows_retry() {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            crate::script::files::XMP_DIRECTORY_SYNC_FAILS.with(|flag| flag.set(false));
        }
    }
    let _reset = Reset;
    let base = folder("directory-flush");
    let mut session = with_data(&base);
    let dir = logged(&mut session, &base, "vc.log(Folder.userData.fsName);");
    let path = PathBuf::from(dir[0].as_str().unwrap()).join("packet.xmp");
    write(&path, format!("\u{FEFF}{PACKET}").as_bytes());
    crate::script::files::XMP_DIRECTORY_SYNC_FAILS.with(|flag| flag.set(true));
    start_framed(
        &mut session,
        &base,
        &format!(
            "Folder.userData; var p = {:?}, reader = new File(p); reader.open('r'); reader.read(7);\n\
             var kept = new XMPFile(p, XMPConst.FILE_UNKNOWN, XMPConst.OPEN_FOR_UPDATE);\n\
             var meta = kept.getXMP(); meta.setProperty(XMPConst.NS_DC, 'format', 'changed'); kept.putXMP(meta);\n\
             var out = []; try {{ kept.closeFile(); out.push('closed'); }} catch (e) {{ out.push(e.message, kept.getXMP().getProperty(XMPConst.NS_DC, 'format').value); }}\n\
             out.push(reader.tell() === 0, reader.read().indexOf('changed') >= 0); reader.close();\n\
             File.saveDialog('pause'); kept.closeFile(); out.push('closed'); vc.log(out);",
            path.to_string_lossy()
        ),
    );
    let paused = pump_to_picker(&mut session);
    crate::script::files::XMP_DIRECTORY_SYNC_FAILS.with(|flag| flag.set(false));
    assert!(paused.is_none(), "the run waits before retrying: {paused:?}");
    assert!(std::fs::read_to_string(&path).unwrap().contains("<dc:format>changed</dc:format>"), "the replacement already wrote the packet");
    assert!(session.script_pick(crate::script::files::PickAnswer::Deny));
    let report = pump_to_picker(&mut session).unwrap().unwrap();
    assert_eq!(report["log"][0], json!(["Script file could not be written", "changed", true, true, "closed"]));
    assert_eq!(report["written"], json!([path.to_string_lossy()]), "the written replacement is reported once");
}

/// The temporary file a sidecar is replaced through is readable by its owner alone while the
/// packet is written to it, and the sidecar keeps its own permission bits.
#[cfg(unix)]
#[test]
fn a_temporary_file_starts_private() {
    use std::os::unix::fs::PermissionsExt;
    let base = folder("private");
    let mut s = with_data(&base);
    let log = logged(
        &mut s,
        &base,
        &format!("var p = Folder.userData.fsName + '/a.xmp'; var f = new File(p); f.open('w'); f.write({PACKET:?}); f.close(); vc.log(p);"),
    );
    let path = PathBuf::from(log[0].as_str().unwrap());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    crate::script::files::XMP_TEMP_MODE.with(|m| m.set(None));
    logged(
        &mut s,
        &base,
        "var x = new XMPFile(Folder.userData.fsName + '/a.xmp', XMPConst.FILE_UNKNOWN, XMPConst.OPEN_FOR_UPDATE);\n\
         var m = x.getXMP(); m.setProperty(XMPConst.NS_DC, 'format', 'changed'); x.putXMP(m); x.closeFile();",
    );
    assert_eq!(crate::script::files::XMP_TEMP_MODE.with(std::cell::Cell::get).map(|m| m & 0o777), Some(0o600));
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o644);
    let _ = std::fs::remove_dir_all(base);
}
