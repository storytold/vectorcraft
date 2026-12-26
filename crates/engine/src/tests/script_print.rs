//! Printing from a script: `Document.print` with `PrintOptions` and its option classes,
//! `app.printPresetsList`, `app.PPDFileList`, and the checks every option and the file go through.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::*;

include!("support/script_print.rs");

#[test]
fn postscript_suffix_recognizes_windows_filename_aliases() {
    use crate::script::dom::postscript_name;

    for suffix in [".", " ", ". .  ", "..."] {
        for prefix in ["", "/exports/", "C:\\exports\\"] {
            let name = format!("{prefix}proof.PS{suffix}");
            assert!(postscript_name(&name, true), "{name}");
            assert!(!postscript_name(&name, false), "{name}");
        }
    }
    for name in ["proof.pdf", "proof.ps\t", "proof.ps\u{a0}", "folder.ps/proof", "folder.ps\\proof"] {
        assert!(!postscript_name(name, true), "{name}");
    }
    assert!(postscript_name("proof.ps", false));
}

/// `Session::prepare_print` checks a `file.print` job without composing it, and the job composes
/// the document as it was when it was prepared, also once the document is closed.
#[test]
fn a_prepared_print_composes_the_document_as_it_was() {
    let base = folder("prepared-document");
    let mut s = session(&base);
    for bad in [
        json!({"path": "/tmp/job.pdf"}),
        json!({"format": "postscript", "level": 1}),
        json!({"settings": {"advanced": {"flattenerPreset": "nope"}}}),
        json!({"includeArtboardFill": "yes"}),
        json!({"settings": {"copies": 0}}),
        json!({"settings": {"artboards": "range", "range": "9"}}),
        json!({"settings": {"artboards": "range", "range": "9", "skipBlank": true}}),
        json!({"settings": {"artboards": "range", "range": "9", "output": {"mode": "separations"}}}),
        json!({"spoolerCopies": true, "format": "postscript"}),
    ] {
        let journaled = s.journal.len();
        assert!(prepared(&mut s, bad.clone()).is_err(), "{bad}");
        assert!(s.print_hand_off.is_none());
        assert_eq!(s.journal.len(), journaled, "{bad}");
    }
    // Whether there is any art to print is known once the job is composed.
    let mut empty = Session::new();
    empty.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    let blank = prepared(&mut empty, json!({"settings": {"artboards": "ignore"}})).unwrap();
    assert!(blank.compose().err().unwrap().to_string().contains("nothing to print"));
    // So is which artboards are blank: they take no part in the limit on pages.
    empty.execute("artboard.new", &json!({"x": 200, "y": 0, "width": 100, "height": 80})).unwrap();
    empty.execute("artboard.new", &json!({"x": 400, "y": 0, "width": 100, "height": 80})).unwrap();
    assert!(prepared(&mut empty, json!({"settings": {"skipBlank": true, "copies": 999}})).is_ok());
    assert!(prepared(&mut empty, json!({"settings": {"copies": 999}})).is_err(), "2,997 pages");
    let tiled = prepared(&mut s, json!({"settings": {"scaling": "tileFull", "tileRange": "99"}})).unwrap();
    assert!(tiled.compose().err().unwrap().to_string().contains("tileRange"));
    let task = prepared(&mut s, json!({"settings": {"copies": 3}})).unwrap();
    assert!(s.print_hand_off.is_none());
    s.execute("artboard.new", &json!({"x": 400, "y": 0, "width": 100, "height": 80})).unwrap();
    let composed = task.compose().unwrap();
    let bytes = composed.bytes.expect("the job is composed");
    assert_eq!(vectorcraft_pdf::info(&bytes, None).unwrap().pages.len(), 6, "two artboards, three copies");
    assert_eq!((&composed.reply["pages"], &composed.reply["format"]), (&json!(6), &json!("pdf")));
    // A print queue that makes the copies gets one, with their number.
    let queued = prepared(&mut s, json!({"spoolerCopies": true, "settings": {"copies": 2, "collate": false}})).unwrap();
    // Past `maxPages` nothing is composed.
    let over = prepared(&mut s, json!({"maxPages": 5, "settings": {"copies": 2}})).unwrap();
    let ps = prepared(&mut s, json!({"format": "postscript"})).unwrap();
    s.execute("file.close", &json!({})).unwrap();
    assert!(s.doc().is_err(), "the document is closed");
    let queued = queued.compose().unwrap();
    assert_eq!(vectorcraft_pdf::info(&queued.bytes.unwrap(), None).unwrap().pages.len(), 3);
    assert_eq!((&queued.reply["pages"], &queued.reply["copies"], &queued.reply["collate"]), (&json!(6), &json!(2), &json!(false)));
    let over = over.compose().unwrap();
    assert!(over.bytes.is_none());
    assert_eq!(over.reply, json!({"pages": 6, "format": "pdf"}), "three artboards now, two copies");
    assert!(ps.compose().unwrap().bytes.is_some_and(|b| b.starts_with(b"%!PS-Adobe-3.0\n")));
    let _ = std::fs::remove_dir_all(base);
}

/// A job past `maxPages` is turned away before its raster effects are flattened.
#[test]
fn file_print_max_pages_turns_a_job_away_before_raster_effects_are_flattened() {
    use crate::cmd::rasterfx::FLATTENED;
    let base = folder("max-pages-raster");
    let mut s = session(&base);
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow"})).unwrap();
    let before = FLATTENED.with(std::cell::Cell::get);
    let r = s.execute("file.print", &json!({"maxPages": 5, "settings": {"copies": 3}})).unwrap();
    assert_eq!((&r["pages"], r.get("dataBase64").is_none()), (&json!(6), true), "{r}");
    assert_eq!(FLATTENED.with(std::cell::Cell::get), before, "nothing was flattened");
    let r = s.execute("file.print", &json!({"maxPages": 6, "settings": {"copies": 3}})).unwrap();
    assert!(r["dataBase64"].is_string(), "{r}");
    assert!(FLATTENED.with(std::cell::Cell::get) > before, "a job that fits is flattened");
    let _ = std::fs::remove_dir_all(base);
}

/// A job past the page limit throws before its raster effects are flattened.
#[test]
fn file_print_max_pages_returns_a_page_cap_error_before_raster_effects_are_flattened() {
    use crate::cmd::rasterfx::FLATTENED;
    let base = folder("max-pages-raster-cap");
    let mut s = session(&base);
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 3})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow"})).unwrap();
    let before = FLATTENED.with(std::cell::Cell::get);
    let e = s.execute("file.print", &json!({"maxPages": 5, "settings": {"copies": 700}})).unwrap_err().to_string();
    assert!(e.contains("more than 2000 pages"), "{e}");
    assert_eq!(FLATTENED.with(std::cell::Cell::get), before, "nothing was flattened");
    let _ = std::fs::remove_dir_all(base);
}

/// A panic while `print` has the fence open for `file.print` closes it again for the next run.
#[test]
fn a_panic_while_printing_leaves_the_fence_closed() {
    let base = folder("panic-unfenced");
    let mut s = session(&base);
    let print = "var o = new PrintOptions(); o.jobOptions.file = new File(Folder.userData.fsName + '/p.pdf'); app.activeDocument.print(o);";
    crate::script::PANIC_WHILE_UNFENCED.with(|p| p.set(true));
    let r = run(&mut s, &base, print);
    crate::script::PANIC_WHILE_UNFENCED.with(|p| p.set(false));
    let e = r.map(|r| panic!("the print ran: {r}")).unwrap_err().to_string();
    assert!(e.contains("a command past the fence failed"), "the run ends at the panic: {e}");
    let e = failure(&mut s, &base, "vc.run('file.print', {});");
    assert!(e.contains("a script cannot run"), "{e}");
}

/// A print to a file a `File` object holds open for writing throws, so the object's bytes written at
/// the end of the run do not replace the printed file.
#[test]
fn print_does_not_write_a_file_open_for_writing() {
    let base = folder("openhandle");
    let mut s = session(&base);
    let dir = data_folder(&mut s, &base);
    let p = quoted(&dir.join("x.pdf"));
    let log = logged(
        &mut s,
        &base,
        &format!(
            "Folder.userData; var w = new File({p}); w.open('w'); w.write('pending');\nvar o = new PrintOptions(); o.jobOptions.file = new File({p});\ntry {{ app.activeDocument.print(o); vc.log('ran'); }} catch (e) {{ vc.log(e.message); }}"
        ),
    );
    assert!(log[0].as_str().unwrap().contains(crate::script::files::OPEN_FOR_WRITING), "{log}");
    assert_eq!(std::fs::read_to_string(dir.join("x.pdf")).unwrap(), "pending", "the File's own bytes");
    let _ = std::fs::remove_dir_all(base);
}
