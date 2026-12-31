//! Export for Screens: sizes (factor, width, height, resolution), presets and sub-folders, Full
//! Document, Include Bleed, per-format settings, ZIP downloads and the settings the document keeps.

use std::collections::BTreeMap;

use super::*;
use serde_json::{Value, json};

include!("../../tests/support/cmd/fileio/tests_screens.rs");

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_zip_is_written_into_the_folder() {
    let mut s = session(1);
    let dir = std::env::temp_dir().join(format!("vc-screens-zip-{}", std::process::id()));
    let folder = dir.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    let r = export(&mut s, json!({"folder": folder, "zip": true, "formats": [{"format": "png"}, {"format": "svg"}]}));
    let zip = std::fs::read(r["path"].as_str().unwrap()).unwrap();
    assert_eq!(super::zip::entries(&zip).unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(dir);
}

/// The files reply `r` names (its `files`, else the zip at its `path`) as they are on disk, by path.
fn on_disk(r: &Value) -> BTreeMap<String, Vec<u8>> {
    let paths: Vec<&str> = match r["path"].as_str() {
        Some(zip) => vec![zip],
        None => r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect(),
    };
    paths.into_iter().map(|p| (p.to_string(), std::fs::read(p).unwrap())).collect()
}

/// [`Session::prepare_screen_export`] runs `document.exportForScreens` and `assets.export` as
/// commands, journaled, and writes nothing; the export it gives writes the files the command
/// writes, with the same names (`-2` included), sub-folders, bytes and reply, into a folder, as a
/// zip in it and without a folder, through the writer it is given. Export for Screens remembers
/// its settings only when successful completion is applied.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_prepared_export_writes_what_the_command_writes() {
    let mut s = session(2);
    s.execute("artboard.setProps", &json!({"index": 0, "name": "Icon"})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "name": "icon"})).unwrap();
    let dir = std::env::temp_dir().join(format!("vc-screens-prepared-{}", std::process::id()));
    let folder = dir.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    let rows = json!([{"format": "png", "suffix": ""}, {"format": "png", "scale": "2x"}, {"format": "svg"}]);
    for zip in [false, true] {
        let p = json!({"folder": folder, "zip": zip, "folders": "rows", "name": "<name>", "formats": rows});
        let want = export(&mut s, p.clone());
        if !zip {
            let names = ["1x/Icon.png", "2x/Icon@2x.png", "SVG/Icon.svg", "1x/icon-2.png", "2x/icon@2x-2.png", "SVG/icon-2.svg"];
            assert_eq!(want["files"], json!(names.map(|n| format!("{folder}/{n}"))));
        }
        let disk = on_disk(&want);
        std::fs::remove_dir_all(&dir).unwrap();
        let journaled = s.journal.len();
        let prepared = s.prepare_screen_export("document.exportForScreens", &p).unwrap();
        assert_eq!((s.journal.len(), s.journal.last().map(|(id, _)| id.as_str())), (journaled + 1, Some("document.exportForScreens")));
        assert!(!dir.exists(), "nothing is written until the export writes");
        let (got, files) = write_prepared(prepared);
        assert_eq!(got, want, "zip: {zip}");
        assert_eq!(files, disk, "zip: {zip}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    // Without a folder, the files come back in the reply and nothing is written.
    let p = json!({"name": "<name>", "formats": rows});
    let want = export(&mut s, p.clone());
    let (got, files) = write_prepared(s.prepare_screen_export("document.exportForScreens", &p).unwrap());
    assert_eq!((got, files.len()), (want, 0));
    // Preparation leaves settings alone; the successful completion applies them.
    let before = s.doc().unwrap().doc.export_settings.clone();
    let mut prepared = s.prepare_screen_export("document.exportForScreens", &json!({"prefix": "pre-", "formats": rows})).unwrap();
    assert_eq!(s.doc().unwrap().doc.export_settings, before);
    let settings = prepared.take_settings().unwrap();
    write_prepared(prepared);
    settings.remember(&mut s);
    assert_eq!(s.doc().unwrap().doc.export_settings.get("prefix"), Some(&json!("pre-")));
    // The Asset Export panel's export.
    s.execute("select.all", &json!({})).unwrap();
    s.execute("assets.add", &json!({"multiple": false})).unwrap();
    let p = json!({"folder": folder, "formats": rows});
    let want = s.execute("assets.export", &p).unwrap();
    let disk = on_disk(&want);
    assert_eq!(disk.len(), 3, "{want}");
    std::fs::remove_dir_all(&dir).unwrap();
    let prepared = s.prepare_screen_export("assets.export", &p).unwrap();
    assert_eq!(s.journal.last().map(|(id, _)| id.as_str()), Some("assets.export"));
    assert_eq!(write_prepared(prepared), (want, disk));
    // An encoder's refusal names the command, as the command's own reply does.
    let p = json!({"folder": folder, "formats": [{"format": "bmp", "colorModel": "cmyk"}]});
    let want = s.execute("assets.export", &p).unwrap_err();
    let got = s.prepare_screen_export("assets.export", &p).unwrap().write(&mut |_: &str, _: &[u8]| Ok(())).unwrap_err();
    assert!(matches!(&got, crate::EngineError::BadParams { cmd, .. } if cmd == "assets.export"), "{got:?}");
    assert_eq!(got.to_string(), want.to_string());
    // The checks come first, as the command's do.
    let journaled = s.journal.len();
    assert!(s.prepare_screen_export("document.exportForScreens", &json!({"range": "9"})).is_err());
    assert_eq!(s.journal.len(), journaled);
    assert!(s.screens_hand_off.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn screen_exports_reject_a_malformed_open_location() {
    let mut s = session(1);
    s.execute("select.all", &json!({})).unwrap();
    s.execute("assets.add", &json!({"multiple": false})).unwrap();
    let settings = s.execute("document.exportSettings", &json!({})).unwrap();
    let p = json!({"formats": [{"format": "svg"}], "openLocation": "true"});
    for id in ["document.exportForScreens", "assets.export"] {
        let run = s.execute(id, &p).unwrap_err();
        let prepare = s.prepare_screen_export(id, &p).err().unwrap();
        for error in [run, prepare] {
            assert!(matches!(&error, crate::EngineError::BadParams { cmd, msg } if cmd == id && msg == "`openLocation` is true or false"), "{error}");
        }
        assert_eq!(s.execute("document.exportSettings", &json!({})).unwrap(), settings);
    }
}

#[test]
fn zip_downloads_round_trip() {
    let mut s = session(2);
    let p = json!({"subfolders": true, "formats": [{"format": "png"}, {"format": "png", "scale": 2}, {"format": "pdf"}]});
    let plain = files(&export(&mut s, p.clone()));
    let mut q = p;
    q["zip"] = json!(true);
    let r = export(&mut s, q);
    let title = super::file_stem(&s.doc().unwrap().doc.title);
    assert_eq!(r["name"], format!("{title}.zip"));
    let zip = b64(&r);
    assert_eq!(r["bytes"].as_u64(), Some(zip.len() as u64));
    let entries = super::zip::entries(&zip).unwrap();
    let names = |files: &[(String, Vec<u8>)]| files.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&entries), names(&plain), "the same files, sub-folders in their names");
    for ((name, zipped), (_, returned)) in entries.iter().zip(&plain) {
        if name.ends_with(".pdf") {
            // A PDF carries the time it was written.
            assert_eq!(vectorcraft_pdf::import(zipped).unwrap().artboards.len(), 1, "{name}");
        } else {
            assert_eq!(zipped, returned, "{name}");
        }
    }
    assert_eq!(r["files"].as_array().unwrap().len(), 6);
}

#[test]
fn zip_archives_store_their_files() {
    let files = [("a.txt", b"hello".to_vec()), ("sub/ünï.png", vec![0u8, 1, 2, 255]), ("empty", vec![])];
    let zip = super::zip::store(&files).unwrap();
    let back = super::zip::entries(&zip).unwrap();
    assert_eq!(back.len(), 3);
    for ((n, b), (m, c)) in files.iter().zip(&back) {
        assert_eq!((*n, b), (m.as_str(), c));
    }
    assert_eq!(super::zip::entries(&super::zip::store::<&str, Vec<u8>>(&[]).unwrap()).unwrap(), vec![]);
    let mut broken = zip.clone();
    let at = broken.windows(5).position(|w| w == b"hello").unwrap();
    broken[at] = b'j';
    assert!(super::zip::entries(&broken).is_err(), "the CRC catches a changed byte");
}

/// The compression method of each file in `zip` (0: stored, 8: deflated), from its central directory.
fn methods(zip: &[u8]) -> Vec<u16> {
    let u16_at = |at: usize| usize::from(u16::from_le_bytes([zip[at], zip[at + 1]]));
    let end = zip.len() - 22;
    let mut at = u32::from_le_bytes(zip[end + 16..end + 20].try_into().unwrap()) as usize;
    (0..u16_at(end + 10))
        .map(|_| {
            let method = u16_at(at + 10) as u16;
            at += 46 + u16_at(at + 28) + u16_at(at + 30) + u16_at(at + 32);
            method
        })
        .collect()
}

#[test]
fn zip_archives_deflate_what_gets_smaller() {
    // A xorshift run: bytes that deflating makes larger.
    let mut x = 0x9E37_79B9u32;
    let noise: Vec<u8> = (0..4096)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect();
    let text = "<rect x=\"5\" y=\"5\" width=\"20\" height=\"20\"/>\n".repeat(100).into_bytes();
    let files = [("art.svg", text.clone()), ("sub/ünï.png", noise.clone()), ("empty", vec![])];
    let zip = super::zip::deflate(&files, super::zip::FIXED_TIME, || false).unwrap();
    assert_eq!(methods(&zip), [8, 0, 0], "the text deflated, the noise and the empty file stored");
    assert!(zip.windows(noise.len()).any(|w| w == noise.as_slice()), "a stored file's bytes are in the archive as they are");
    assert!(zip.len() < super::zip::store(&files).unwrap().len());
    let back = super::zip::entries(&zip).unwrap();
    assert_eq!(back.len(), 3);
    for ((n, b), (m, c)) in files.iter().zip(&back) {
        assert_eq!((*n, b), (m.as_str(), c));
    }
    assert_eq!(super::zip::deflate(&files, super::zip::FIXED_TIME, || false).unwrap(), zip, "the same files, the same archive");
}

#[test]
fn zip_exports_deflate_their_files() {
    let mut s = session(1);
    for i in 0..40 {
        s.execute("shape.rectangle", &json!({"x": i % 30, "y": i % 20, "width": 8, "height": 6})).unwrap();
    }
    let p = json!({"formats": [{"format": "svg"}, {"format": "png"}]});
    let plain = files(&export(&mut s, p.clone()));
    let mut q = p;
    q["zip"] = json!(true);
    let r = export(&mut s, q);
    let zip = b64(&r);
    assert_eq!(super::zip::entries(&zip).unwrap(), plain, "every file comes back byte for byte");
    let svg = plain.iter().position(|(n, _)| n.ends_with(".svg")).unwrap();
    let png = plain.iter().position(|(n, _)| n.ends_with(".png")).unwrap();
    let methods = methods(&zip);
    assert_eq!((methods[svg], methods[png]), (8, 0), "the SVG deflated, the PNG stored");
    assert!(zip.len() < super::zip::store(&plain).unwrap().len(), "smaller than the stored archive");
    assert_eq!(r["bytes"].as_u64(), Some(zip.len() as u64));
}
