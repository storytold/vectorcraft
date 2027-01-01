//! File I/O through MCP: every readable format opens headless, `export` sends one
//! `document.export` call whatever the backend, and `save_file` one `app.save` call.

use std::io::{BufRead, BufReader, Write};

use serde_json::{Value, json};

use super::TempFolder;
use crate::{Backend, Headless, Remote, Server, call_tool, tool_definitions};

/// The path of `name` in `dir`, as a string.
fn tmp(dir: &TempFolder, name: &str) -> String {
    dir.file(name).to_string_lossy().to_string()
}

fn text(r: &crate::ToolResult) -> Value {
    assert!(!r.is_error, "{r:?}");
    serde_json::from_str(r.content[0]["text"].as_str().unwrap()).unwrap()
}

/// A headless session with two artboards of different widths (100 and 40 pt) and a rectangle.
fn two_boards() -> Headless {
    let mut h = Headless::new();
    h.call("engine.execute", json!({"command": "file.new", "params": {"width": 100, "height": 50, "artboards": 2}})).unwrap();
    h.call("engine.execute", json!({"command": "artboard.setProps", "params": {"index": 1, "width": 40}})).unwrap();
    h.call("engine.execute", json!({"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 20, "height": 20}})).unwrap();
    h
}

#[test]
fn headless_opens_pdf_ai_and_templates() {
    let dir = TempFolder::new("fileio-open");
    let mut h = two_boards();
    let pdf = h.call("engine.execute", json!({"command": "document.serialize", "params": {"format": "pdf"}})).unwrap();
    let pdf = vectorcraft_format::base64_decode(pdf["dataBase64"].as_str().unwrap()).unwrap();
    for name in ["x.pdf", "x.ai"] {
        let path = tmp(&dir, name);
        std::fs::write(&path, &pdf).unwrap();
        let r = text(&call_tool(&mut h, "open_file", &json!({"path": path})));
        assert_eq!(r["title"], name);
        assert_eq!(h.session.doc().unwrap().doc.artboards.len(), 2, "one artboard per page");
    }
    let ait = tmp(&dir, "x.ait");
    std::fs::write(&ait, &pdf).unwrap();
    let r = text(&call_tool(&mut h, "open_file", &json!({"path": ait})));
    assert!(r["title"].as_str().unwrap().starts_with("Untitled-"), "{r}");
    let saved = h.call("engine.execute", json!({"command": "file.saveAsTemplate", "params": {"path": tmp(&dir, "t.vectorcraft")}})).unwrap();
    let tpl = tmp(&dir, "t.vctemplate");
    assert_eq!(saved["path"], tpl.as_str(), "saved with the template's extension: {saved}");
    let r = text(&call_tool(&mut h, "open_file", &json!({"path": tpl})));
    assert!(r["title"].as_str().unwrap().starts_with("Untitled-"), "{r}");
    assert_eq!(h.session.doc().unwrap().path, None, "Save asks for a new name");
}

#[test]
fn headless_open_of_an_open_file_brings_it_to_the_front_with_its_edits() {
    let dir = TempFolder::new("fileio-reopen");
    let mut h = two_boards();
    let path = tmp(&dir, "a.vectorcraft");
    text(&call_tool(&mut h, "save_file", &json!({"path": path})));
    // An edit that is not saved, then another document in front.
    h.call("engine.execute", json!({"command": "shape.ellipse", "params": {"x": 50, "y": 10, "width": 20, "height": 20}})).unwrap();
    let edited = h.call("document.json", json!({})).unwrap();
    h.call("engine.execute", json!({"command": "file.new", "params": {"width": 10, "height": 10}})).unwrap();
    // The same file, also spelled another way.
    let other = format!("{}/./a.vectorcraft", dir.file("").to_string_lossy().trim_end_matches('/'));
    for given in [&path, &other] {
        let r = text(&call_tool(&mut h, "open_file", &json!({"path": given})));
        assert_eq!(r["activated"], true, "{r}");
        assert_eq!(h.session.documents().len(), 2, "no second copy of the file: {r}");
        assert_eq!(h.call("document.json", json!({})).unwrap(), edited, "the open document, edits and all, is in front");
        h.call("engine.execute", json!({"command": "document.activate", "params": {"index": 1}})).unwrap();
    }
    // `file.open` does the same; `document.open` reads the file, without the edit, as a new document.
    let r = text(&call_tool(&mut h, "run_command", &json!({"command": "file.open", "params": {"path": path}})));
    assert_eq!(r["activated"], true, "{r}");
    assert_eq!(h.call("document.json", json!({})).unwrap(), edited);
    assert_eq!(r["fileInfoTitle"], h.call("document.inspect", json!({})).unwrap()["fileInfoTitle"], "{r}");
    assert!(r.get("restored").is_none(), "no file was read: {r}");
    text(&call_tool(&mut h, "run_command", &json!({"command": "document.open", "params": {"path": path}})));
    assert_eq!(h.session.documents().len(), 3);
    assert_ne!(h.call("document.json", json!({})).unwrap(), edited, "the file as it was saved");
    // Of the two documents from this file, the one in front stays there.
    let r = text(&call_tool(&mut h, "open_file", &json!({"path": path})));
    assert_eq!((r["activated"].as_bool(), h.session.active_index()), (Some(true), Some(2)), "{r}");
}

/// [`two_boards`] with its art exported as `a.dxf` in `dir`, a file Save does not write back to,
/// and that file open as the second document → (session, the file's path).
fn open_dxf(dir: &TempFolder) -> (Headless, String) {
    let mut h = two_boards();
    let path = tmp(dir, "a.dxf");
    text(&call_tool(&mut h, "export", &json!({"path": path, "format": "dxf"})));
    assert_opens_new(&mut h, &json!({"path": path}));
    assert_eq!((h.session.documents().len(), h.session.doc().unwrap().path.as_deref()), (2, None));
    (h, path)
}

/// `open_file` with `args` reads the file into a new document in front.
fn assert_opens_new(h: &mut Headless, args: &Value) {
    let before = h.session.documents().len();
    let r = text(&call_tool(h, "open_file", args));
    assert!(r.get("activated").is_none(), "read into a new document: {r}");
    assert_eq!((h.session.documents().len(), h.session.active_index()), (before + 1, Some(before)), "{r}");
}

/// `open_file` with `args` brings the open document `index` to the front → its answer.
fn assert_brings_forward(h: &mut Headless, args: &Value, index: usize) -> Value {
    let before = h.session.documents().len();
    let r = text(&call_tool(h, "open_file", args));
    assert_eq!(r["activated"], true, "{r}");
    assert_eq!((h.session.documents().len(), h.session.active_index()), (before, Some(index)), "{r}");
    r
}

/// A document converted from a file Save does not write back to comes to the front with its unsaved
/// edits when the file is opened again, also once the file is gone.
#[test]
fn headless_open_of_a_converted_file_brings_its_document_to_the_front() {
    let dir = TempFolder::new("fileio-reopen-dxf");
    let (mut h, path) = open_dxf(&dir);
    h.call("engine.execute", json!({"command": "shape.ellipse", "params": {"x": 50, "y": 10, "width": 20, "height": 20}})).unwrap();
    let edited = h.call("document.json", json!({})).unwrap();
    h.call("engine.execute", json!({"command": "document.activate", "params": {"index": 0}})).unwrap();
    let r = assert_brings_forward(&mut h, &json!({"path": path}), 1);
    assert_eq!(r["format"], "dxf", "the format of the file asked for: {r}");
    for none in [json!(null), json!({})] {
        let r = h.open(&json!({"path": path, "params": none})).unwrap();
        assert_eq!(r["activated"], true, "no parameters are given: {r}");
    }
    assert_eq!(h.call("document.json", json!({})).unwrap(), edited, "with its edits");
    h.call("engine.execute", json!({"command": "document.activate", "params": {"index": 0}})).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_brings_forward(&mut h, &json!({"path": path}), 1);
}

/// A converted document counts as its file only until it is saved under a name.
#[test]
fn a_converted_document_saved_under_a_name_no_longer_stands_for_its_file() {
    let dir = TempFolder::new("fileio-reopen-saved");
    let (mut h, path) = open_dxf(&dir);
    let named = tmp(&dir, "b.vectorcraft");
    text(&call_tool(&mut h, "save_file", &json!({"path": named})));
    assert_opens_new(&mut h, &json!({"path": path}));
    assert_brings_forward(&mut h, &json!({"path": named}), 1);
    assert_brings_forward(&mut h, &json!({"path": path}), 2);
}

/// A converted document can't be reverted to its file, so a file that changed on disk since opens
/// as a new document.
#[test]
fn a_converted_file_that_changed_on_disk_opens_again() {
    let dir = TempFolder::new("fileio-reopen-changed");
    let (mut h, path) = open_dxf(&dir);
    h.call("engine.execute", json!({"command": "document.activate", "params": {"index": 0}})).unwrap();
    h.call("engine.execute", json!({"command": "shape.rectangle", "params": {"x": 40, "y": 10, "width": 20, "height": 20}})).unwrap();
    let longer = tmp(&dir, "longer.dxf");
    text(&call_tool(&mut h, "export", &json!({"path": longer, "format": "dxf"})));
    let size = |p: &str| std::fs::metadata(p).unwrap().len();
    assert!(size(&longer) > size(&path));
    std::fs::copy(&longer, &path).unwrap();
    assert_opens_new(&mut h, &json!({"path": path}));
    assert_brings_forward(&mut h, &json!({"path": path}), 2);
}

/// A file opened with import options can be another document than the file opened without them.
#[test]
fn a_converted_file_opened_with_import_options_opens_again() {
    let dir = TempFolder::new("fileio-reopen-options");
    let (mut h, path) = open_dxf(&dir);
    assert_opens_new(&mut h, &json!({"path": path, "params": {"density": 7}}));
    // The document opened with options isn't the one that comes forward, though it is in front.
    assert_brings_forward(&mut h, &json!({"path": path}), 1);
    h.call("engine.execute", json!({"command": "file.close", "params": {"index": 1}})).unwrap();
    for options in [
        json!({"path": path, "dxf": {"mergeLayers": true}}),
        json!({"path": path, "colorMode": "cmyk"}),
        json!({"path": path, "loadDocumentFonts": true}),
    ] {
        text(&call_tool(&mut h, "run_command", &json!({"command": "document.open", "params": options})));
    }
    assert_opens_new(&mut h, &json!({"path": path}));
}

/// A document whose own file is asked for comes before one converted from that file.
#[test]
fn a_document_with_the_file_as_its_own_comes_before_a_converted_one() {
    let dir = TempFolder::new("fileio-reopen-own");
    let (mut h, path) = open_dxf(&dir);
    h.call("engine.execute", json!({"command": "file.new", "params": {"width": 10, "height": 10}})).unwrap();
    assert_brings_forward(&mut h, &json!({"path": path}), 1);
    h.call("engine.execute", json!({"command": "document.activate", "params": {"index": 2}})).unwrap();
    h.session.doc_mut().unwrap().path = Some(path.clone());
    // The converted document is in front.
    h.call("engine.execute", json!({"command": "document.activate", "params": {"index": 1}})).unwrap();
    assert_brings_forward(&mut h, &json!({"path": path}), 2);
}

/// A template opens as a new untitled document each time, by opening it and by New from Template.
#[test]
fn a_template_opens_again_each_time() {
    let dir = TempFolder::new("fileio-reopen-template");
    let (mut h, path) = open_dxf(&dir);
    let template = tmp(&dir, "t.vctemplate");
    h.call("engine.execute", json!({"command": "file.saveAsTemplate", "params": {"path": template}})).unwrap();
    for _ in 0..2 {
        assert_opens_new(&mut h, &json!({"path": template}));
    }
    h.call("engine.execute", json!({"command": "file.close", "params": {"index": 1}})).unwrap();
    h.call("engine.execute", json!({"command": "file.newFromTemplate", "params": {"path": path}})).unwrap();
    assert_opens_new(&mut h, &json!({"path": path}));
}

/// A session confined to some folders gets no document whose file lies outside them, one that is
/// already open included, whichever way it asks.
#[test]
fn headless_open_of_an_open_file_outside_the_read_folders_is_refused() {
    let dir = TempFolder::new("fileio-reopen-confined");
    let granted = dir.file("granted");
    std::fs::create_dir(&granted).unwrap();
    let mut h = two_boards();
    let path = tmp(&dir, "a.vectorcraft");
    text(&call_tool(&mut h, "save_file", &json!({"path": path})));
    h.call("engine.execute", json!({"command": "file.new", "params": {"width": 10, "height": 10}})).unwrap();
    let front = h.call("document.json", json!({})).unwrap();
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&granted], &[]).unwrap();
    let mut h = h.with_automation_roots(roots);
    let r = call_tool(&mut h, "open_file", &json!({"path": path}));
    assert!(r.is_error && r.content[0]["text"].as_str().unwrap().contains("outside the read root"), "{r:?}");
    // Called straight on the session, not through `Backend::call`.
    let e = h.open(&json!({"path": path})).unwrap_err();
    assert!(e.contains("outside the read root"), "{e}");
    assert_eq!(h.session.documents().len(), 2);
    assert_eq!(h.call("document.json", json!({})).unwrap(), front, "the document in front stays there");
}

/// A file tool given a path that is not a string is an error: `save_file` does not write over the document's own file, and
/// `screenshot` does not answer without the file it was asked to write.
#[test]
fn a_tool_path_that_is_not_a_string_is_refused() {
    let dir = TempFolder::new("fileio-path-type");
    let mut h = two_boards();
    let own = tmp(&dir, "own.vectorcraft");
    text(&call_tool(&mut h, "save_file", &json!({"path": own})));
    let before = std::fs::read(&own).unwrap();
    h.call("engine.execute", json!({"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 5, "height": 5}})).unwrap();
    let wrong = json!([tmp(&dir, "copy.vectorcraft")]);
    for tool in ["save_file", "screenshot", "export"] {
        let r = call_tool(&mut h, tool, &json!({"path": wrong, "format": "svg"}));
        assert!(r.is_error && r.content[0]["text"].as_str().unwrap().contains("`path` must be a string"), "{tool}: {r:?}");
    }
    for (method, params) in [
        ("app.open", json!({"path": wrong})),
        ("app.save", json!({"path": wrong})),
        ("ui.render", json!({"path": wrong})),
        ("engine.execute", json!({"command": "file.open", "params": {"path": wrong}})),
    ] {
        let e = h.call(method, params).unwrap_err();
        assert!(e.contains("`path` must be a string"), "{method}: {e}");
    }
    // The type is checked before Save looks for a document.
    let save = json!({"command": "file.save", "params": {"path": wrong}});
    assert!(Headless::new().call("engine.execute", save).unwrap_err().contains("`path` must be a string"));
    assert_eq!(Headless::new().call("app.save", json!({"path": wrong})).unwrap_err(), "`path` must be a string");
    assert_eq!(std::fs::read(&own).unwrap(), before, "the document's own file is not written");
    assert_eq!(h.session.documents().len(), 1);
}

#[test]
fn a_rendered_picture_does_not_replace_the_open_drawing_through_a_link() {
    let dir = TempFolder::new("fileio-render-link");
    let mut h = two_boards();
    let (own, link) = (tmp(&dir, "own.vectorcraft"), tmp(&dir, "picture.png"));
    text(&call_tool(&mut h, "save_file", &json!({"path": own})));
    let before = std::fs::read(&own).unwrap();
    std::fs::hard_link(&own, &link).unwrap();
    let e = h.call("ui.render", json!({"path": link})).unwrap_err();
    assert!(e.contains("the file of an open document"), "{e}");
    assert_eq!(std::fs::read(&own).unwrap(), before);
}

#[test]
fn export_tool_lists_engine_formats_and_options() {
    let tools = tool_definitions();
    let export = tools.iter().find(|t| t["name"] == "export").unwrap();
    let props = &export["inputSchema"]["properties"];
    let mut listed = props["format"]["enum"].as_array().unwrap().clone();
    if !vectorcraft_engine::dwg::DECODES {
        // Web builds and FreeBSD on aarch64 don't offer DWG. The list below is the other builds'.
        assert!(!listed.contains(&json!("dwg")));
        listed.push(json!("dwg"));
    }
    assert_eq!(
        json!(listed),
        json!([
            "vectorcraft",
            "svg",
            "svgz",
            "pdf",
            "ai",
            "png",
            "jpg",
            "gif",
            "webp",
            "tiff",
            "bmp",
            "template",
            "png8",
            "txt",
            "dxf",
            "eps",
            "emf",
            "wmf",
            "hpgl",
            "tga",
            "psd",
            "jxl",
            "cmx",
            "pict",
            "dwg"
        ])
    );
    for k in ["artboard", "range", "options"] {
        assert!(props.get(k).is_some(), "export takes {k}");
    }
    // The description names every format of the enum.
    let words: Vec<&str> = export["description"].as_str().unwrap().split(|c: char| !c.is_ascii_alphanumeric()).collect();
    for f in props["format"]["enum"].as_array().unwrap() {
        assert!(words.contains(&f.as_str().unwrap()), "{f}");
    }
    let open = tools.iter().find(|t| t["name"] == "open_file").unwrap();
    assert!(open["description"].as_str().unwrap().contains(".ait"));
    assert!(open["description"].as_str().unwrap().contains(".eps, .epsf, .ps, "), "{open}");
    assert!(open["description"].as_str().unwrap().contains(".bmp, .dib, .rle, .tga, .vda, .icb, .vst, "), "{open}");
}

/// A fake app that records `engine.execute` calls and answers each with an empty object.
fn recording_app() -> (String, std::thread::JoinHandle<Vec<Value>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let h = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut out = &stream;
        let mut seen = vec![];
        for line in BufReader::new(&stream).lines() {
            let msg: Value = serde_json::from_str(&line.unwrap()).unwrap();
            writeln!(out, "{}", json!({"id": msg["id"], "ok": true, "result": {}})).unwrap();
            // The connection's token comes first; the calls after it are recorded.
            if msg["method"] != craft::automation::security::AUTH_METHOD {
                seen.push(msg);
            }
        }
        seen
    });
    (addr, h)
}

#[test]
fn export_is_the_same_call_in_the_app_and_headless() {
    let args = json!({"format": "png", "artboard": 1, "options": {"scale": 2, "artboard": 0, "range": "1-2"}});
    let (addr, app) = recording_app();
    let mut remote = Remote::connect(&addr, "test").unwrap();
    assert!(!call_tool(&mut remote, "export", &args).is_error);
    drop(remote);
    let seen = app.join().unwrap();
    assert_eq!(seen[0]["method"], "engine.execute");
    assert_eq!(seen[0]["params"], json!({"command": "document.export", "params": {"format": "png", "artboard": 1, "scale": 2}}));

    // Headless runs that very call: artboard 1 (40 pt wide) at scale 2.
    let mut h = two_boards();
    let r = text(&call_tool(&mut h, "export", &args));
    let png = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    assert_eq!(&png[16..20], 80u32.to_be_bytes(), "IHDR width");
    let direct = h.call("engine.execute", seen[0]["params"].clone()).unwrap();
    assert_eq!(direct["dataBase64"], r["dataBase64"]);
}

#[test]
fn the_raster_scale_leaves_other_formats_alone() {
    // DXF's own `scale` (drawing units per mm) comes through `options`; the raster one would resize
    // the drawing and leave its units unset.
    let mut h = two_boards();
    let dxf = |h: &mut Headless, args: Value| text(&call_tool(h, "export", &args))["dataBase64"].clone();
    let plain = dxf(&mut h, json!({"format": "dxf"}));
    assert!(dxf(&mut h, json!({"format": "dxf", "scale": 2})) == plain, "the raster scale changed the DXF");
    assert!(dxf(&mut h, json!({"format": "dxf", "options": {"scale": 2}})) != plain, "the DXF scale was dropped");
}

#[test]
fn exporting_native_keeps_the_document_path() {
    let dir = TempFolder::new("fileio-keep-path");
    let mut h = two_boards();
    let doc = tmp(&dir, "keep.vectorcraft");
    h.call("app.save", json!({"path": doc})).unwrap();
    let copy = tmp(&dir, "copy.vectorcraft");
    let r = text(&call_tool(&mut h, "export", &json!({"path": copy})));
    assert_eq!(r["format"], "vectorcraft");
    assert_eq!(h.session.doc().unwrap().path.as_deref(), Some(doc.as_str()));
    // PDF range through the tool: one page.
    let pdf = text(&call_tool(&mut h, "export", &json!({"format": "pdf", "range": "2"})));
    let pdf = vectorcraft_format::base64_decode(pdf["dataBase64"].as_str().unwrap()).unwrap();
    assert_eq!(pdf_pages(&pdf), 1);
    // An .ai export holds every artboard by default and one artboard with a range, and the document keeps its path.
    for (args, pages) in [(json!({"format": "ai"}), 2), (json!({"format": "ai", "range": "2"}), 1)] {
        let ai = text(&call_tool(&mut h, "export", &args));
        assert_eq!(ai["format"], "ai");
        assert_eq!(pdf_pages(&vectorcraft_format::base64_decode(ai["dataBase64"].as_str().unwrap()).unwrap()), pages, "{args}");
    }
    assert_eq!(h.session.doc().unwrap().path.as_deref(), Some(doc.as_str()));
}

/// The bytes `save_file` writes to `name` in `dir` with `args`.
fn saved_with(h: &mut Headless, dir: &TempFolder, name: &str, mut args: Value) -> Vec<u8> {
    let path = tmp(dir, name);
    args["path"] = json!(path);
    let r = text(&call_tool(h, "save_file", &args));
    assert_eq!(r["format"], "vectorcraft", "{r}");
    std::fs::read(&path).unwrap()
}

/// `save_file` without a path saves a document opened from a library graphic to its library, and
/// still asks for a path for any other document without a file.
#[test]
fn save_file_puts_an_edited_library_graphic_back() {
    let mut h = Headless::new();
    let mut run = |command: &str, params: Value| h.call("engine.execute", json!({"command": command, "params": params})).unwrap();
    run("file.new", json!({"width": 100, "height": 100}));
    run("library.create", json!({"name": "Brand"}));
    let id = run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    let item = run("library.add", json!({"kind": "graphic", "ids": [id], "name": "Logo"}))["id"].clone();
    assert!(h.call("app.save", json!({})).unwrap_err().contains("missing `path`"));
    let mut run = |command: &str, params: Value| h.call("engine.execute", json!({"command": command, "params": params})).unwrap();
    run("library.editGraphic", json!({"item": item}));
    run("shape.rectangle", json!({"x": 50, "y": 0, "width": 10, "height": 10}));
    let r = h.call("app.save", json!({})).unwrap();
    assert_eq!((&r["kind"], &r["item"]), (&json!("graphic"), &item));
    assert!(h.session.libraries.get("Brand").unwrap().graphics[0].width > 50.0);
}

#[test]
fn save_file_takes_the_native_save_options() {
    let dir = TempFolder::new("fileio-save-options");
    let mut h = two_boards();
    let gz = saved_with(&mut h, &dir, "gz.vectorcraft", json!({"compress": true}));
    assert_eq!(gz[..2], [0x1f, 0x8b], "gzipped");
    let plain = saved_with(&mut h, &dir, "plain.vectorcraft", json!({"compress": false}));
    assert_eq!(plain[0], b'{', "plain JSON");
    let nodes = h.session.doc().unwrap().doc.node_count();
    for name in ["gz.vectorcraft", "plain.vectorcraft"] {
        let mut back = Headless::new();
        text(&call_tool(&mut back, "open_file", &json!({"path": tmp(&dir, name)})));
        assert_eq!(back.session.doc().unwrap().doc.node_count(), nodes, "{name} reopens");
    }
    let opt = saved_with(&mut h, &dir, "opt.vectorcraft", json!({"options": {"compress": true}}));
    assert_eq!(opt[..2], [0x1f, 0x8b], "`options` carries them too");
    let v3: Value = serde_json::from_slice(&saved_with(&mut h, &dir, "v3.vectorcraft", json!({"version": 3, "preview": null}))).unwrap();
    assert_eq!(v3["version"], 3);
    let shown = saved_with(&mut h, &dir, "preview.vectorcraft", json!({"preview": true}));
    assert!(vectorcraft_format::preview(&shown).is_some(), "a preview");
    assert!(vectorcraft_format::preview(&plain).is_some(), "on by default");
    let without = saved_with(&mut h, &dir, "no-preview.vectorcraft", json!({"preview": false}));
    assert!(vectorcraft_format::preview(&without).is_none(), "false leaves it out");
    // `precision` rounds the path coordinates of that save only.
    let mut p = Headless::new();
    p.call("engine.execute", json!({"command": "file.new", "params": {"width": 100, "height": 100}})).unwrap();
    p.call("engine.execute", json!({"command": "path.create", "params": {"anchors": [{"x": 10.123456, "y": 20.654321}, {"x": 30.5, "y": 40.25}]}}))
        .unwrap();
    let exact = String::from_utf8(saved_with(&mut p, &dir, "exact.vectorcraft", json!({"compress": false}))).unwrap();
    assert!(exact.contains("10.123456") && exact.contains("20.654321"), "{exact}");
    let rounded = String::from_utf8(saved_with(&mut p, &dir, "rounded.vectorcraft", json!({"compress": false, "precision": 1}))).unwrap();
    assert!(!rounded.contains("10.123456") && !rounded.contains("20.654321") && rounded.contains("20.7"), "{rounded}");
    // Version 2 files can't be compressed: the engine's error comes back.
    let r = call_tool(&mut h, "save_file", &json!({"path": tmp(&dir, "v2.vectorcraft"), "version": 2, "compress": true}));
    assert!(r.is_error && r.content[0]["text"].as_str().unwrap().contains("can't be compressed"), "{r:?}");

    // The options are in the schema; a misspelled one is still refused.
    let mut s = Server::new(Box::new(Headless::with_document()));
    let call = |s: &mut Server, args: Value| {
        s.handle(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "save_file", "arguments": args}})).unwrap()
    };
    let r = call(&mut s, json!({"path": tmp(&dir, "ok.vectorcraft"), "compress": true}));
    assert_eq!(r["result"]["isError"], false, "{r}");
    let r = call(&mut s, json!({"path": tmp(&dir, "typo.vectorcraft"), "compresss": true}));
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert!(r["error"]["message"].as_str().unwrap().contains("unknown argument `compresss`"), "{r}");
}

/// `warnings` name each native save option the written format doesn't read, and a top-level option
/// that disagrees with the same key in `options` is an error.
#[test]
fn save_file_warns_about_options_it_does_not_use() {
    let dir = TempFolder::new("fileio-unused-options");
    let mut h = two_boards();
    let warnings = |r: &Value| -> Vec<String> { r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect() };
    let ignored = |w: &[String], key: &str| w.iter().any(|w| w.starts_with(&format!("`{key}` was not used")));

    // SVG reads none of them, at the top level or in `options`.
    let path = tmp(&dir, "ignored.svg");
    let r = text(&call_tool(&mut h, "save_file", &json!({"path": path, "compress": true, "version": 3, "options": {"preview": true}})));
    assert_eq!(r["format"], "svg", "{r}");
    let w = warnings(&r);
    assert!(ignored(&w, "compress") && ignored(&w, "version") && ignored(&w, "options.preview"), "{w:?}");
    assert_eq!(w.iter().filter(|w| w.starts_with("`compress`")).count(), 1, "said once: {w:?}");
    assert!(w.iter().any(|w| w.contains("SVG")), "names the format: {w:?}");
    assert!(std::fs::read(&path).unwrap().starts_with(b"<"), "plain SVG");
    // A .ai file reads `compress` but not `version`.
    let r = text(&call_tool(&mut h, "save_file", &json!({"path": tmp(&dir, "ignored.ai"), "compress": false, "version": 3})));
    let w = warnings(&r);
    assert!(ignored(&w, "version") && !ignored(&w, "compress"), "{w:?}");
    // `precision` is read by native files only.
    let r = text(&call_tool(&mut h, "save_file", &json!({"path": tmp(&dir, "ignored-precision.svg"), "precision": 2})));
    assert!(ignored(&warnings(&r), "precision"), "{r}");

    // A top-level value that disagrees with `options` is refused, and nothing is written.
    let path = tmp(&dir, "both.vectorcraft");
    let r = call_tool(&mut h, "save_file", &json!({"path": path, "compress": true, "options": {"compress": false}}));
    let e = r.content[0]["text"].as_str().unwrap();
    assert!(r.is_error && e.contains("`compress: true` and `options.compress: false` disagree"), "{r:?}");
    assert!(!std::path::Path::new(&path).exists(), "nothing is written");
    // Nothing to say when they agree or when every option applies.
    for mut args in
        [json!({"compress": true, "options": {"compress": true}}), json!({"compress": false, "version": 3, "preview": true, "precision": 4})]
    {
        args["path"] = json!(tmp(&dir, "quiet.vectorcraft"));
        let r = text(&call_tool(&mut h, "save_file", &args));
        assert_eq!(r["warnings"], json!([]), "{args}: {r}");
    }

    // The app's save writes the notes on the top-level options and on `options` itself; the reply
    // is the app's, with nothing added.
    struct App;
    impl Backend for App {
        fn call(&mut self, _: &str, _: Value) -> Result<Value, String> {
            Ok(json!({"path": "/out/a.svg", "format": "svg", "warnings": ["the app's own warning"]}))
        }
        fn has_ui(&self) -> bool {
            true
        }
        fn describe(&self) -> String {
            "app".into()
        }
    }
    let r = text(&call_tool(&mut App, "save_file", &json!({"path": "/out/a.svg", "compress": true, "options": {"preview": true}})));
    assert_eq!(warnings(&r), ["the app's own warning"], "{r}");
}

/// The notes on `options` name the `.ai` file the save writes, as the note on a top-level option
/// does: a legacy `.ai` for `aiVersion: "7"` (beside `pdfCompatible: false` too, which it notes), a
/// non-PDF-compatible `.ai` for `pdfCompatible: false`, and a PDF-compatible `.ai` otherwise, also
/// when the save reuses the options the document was last saved with.
#[test]
fn save_file_notes_name_the_ai_file_it_writes() {
    let dir = TempFolder::new("fileio-ai-notes");
    let mut h = Headless::with_document();
    let notes = |r: &Value| -> Vec<String> {
        r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("was not used")).map(str::to_string).collect()
    };
    for (name, options, label) in [
        ("legacy.ai", json!({"aiVersion": "7", "preview": true}), "legacy .ai (version 7)"),
        ("legacy-no-pdf.ai", json!({"aiVersion": "7", "pdfCompatible": false, "preview": true}), "legacy .ai (version 7)"),
        ("no-pdf.ai", json!({"pdfCompatible": false, "preview": true}), "non-PDF-compatible .ai"),
        ("pdf.ai", json!({"pdfCompatible": true, "preview": true}), "PDF-compatible .ai"),
    ] {
        let r = text(&call_tool(&mut h, "save_file", &json!({"path": tmp(&dir, name), "version": 3, "options": options})));
        // A legacy `.ai` doesn't read `pdfCompatible` either.
        let unread = |k: &str| options.get(k).is_some() && (k != "pdfCompatible" || label.starts_with("legacy"));
        let expected: Vec<String> = std::iter::once("version".to_string())
            .chain(["pdfCompatible", "preview"].into_iter().filter(|k| unread(k)).map(|k| format!("options.{k}")))
            .map(|k| format!("`{k}` was not used: {label} files don't read it"))
            .collect();
        assert_eq!(notes(&r), expected, "{name}: {r}");
    }
    // A save given no option the file reads writes it as last saved: a legacy `.ai` again.
    text(&call_tool(&mut h, "save_file", &json!({"path": tmp(&dir, "again.ai"), "options": {"aiVersion": "7"}})));
    let r = text(&call_tool(&mut h, "save_file", &json!({"path": tmp(&dir, "again.ai"), "options": {"preview": true}})));
    assert_eq!(notes(&r), ["`options.preview` was not used: legacy .ai (version 7) files don't read it"], "{r}");
    assert!(std::fs::read(tmp(&dir, "again.ai")).unwrap().starts_with(b"%!PS"), "a legacy .ai is written");
}

#[test]
fn save_file_is_the_same_call_in_the_app_and_headless() {
    let dir = TempFolder::new("fileio-app-save");
    let path = tmp(&dir, "app.vectorcraft");
    let (addr, app) = recording_app();
    let mut remote = Remote::connect(&addr, "test").unwrap();
    let args =
        json!({"path": path, "compress": true, "version": 3, "preview": null, "precision": 2, "options": {"preview": true}, "acknowledgeLoss": true});
    assert!(!call_tool(&mut remote, "save_file", &args).is_error);
    drop(remote);
    let seen = app.join().unwrap();
    assert_eq!(seen[0]["method"], "app.save");
    let want =
        json!({"path": path, "compress": true, "version": 3, "precision": 2, "options": {"preview": true}, "acknowledgeLoss": true, "wait": true});
    assert_eq!(seen[0]["params"], want);
}

/// `save_file` and `export` take `acknowledgeLoss`, which the refusal to replace a file that opened
/// with losses asks for. A value they don't take is an error, and nothing is written.
#[test]
fn save_file_and_export_replace_a_file_that_opened_with_losses_when_told_to() {
    let dir = TempFolder::new("fileio-lossy");
    let shapes = r##"<rect width="9" height="9" fill="lab(1 2 3)"/><rect x="20" width="9" height="9" fill="#f00"/>"##;
    let lossy = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48">{shapes}</svg>"#);
    // A selection is exported with the answer in `options`.
    for (tool, name) in [("save_file", "save.svg"), ("export", "export.svg"), ("export", "selection.svg")] {
        let selection = name == "selection.svg";
        let path = tmp(&dir, name);
        std::fs::write(&path, &lossy).unwrap();
        let answer = |loss: Value| {
            if selection {
                json!({"path": path, "selection": true, "options": {"acknowledgeLoss": loss}})
            } else {
                json!({"path": path, "acknowledgeLoss": loss})
            }
        };
        // Through the server, whose schema check refuses an argument the tool doesn't list.
        let mut s = Server::new(Box::new(Headless::new()));
        let mut call = |tool: &str, args: Value| {
            s.handle(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}})).unwrap()["result"]
                .clone()
        };
        assert_eq!(call("open_file", json!({"path": path}))["isError"], false);
        assert_eq!(call("run_command", json!({"command": "select.all"}))["isError"], false);
        for (loss, says) in [
            (json!(null), "pass acknowledgeLoss"),
            (json!(false), "pass acknowledgeLoss"),
            (json!("true"), "`acknowledgeLoss` must be true"),
            (json!([1]), "`acknowledgeLoss` must be true"),
        ] {
            let r = call(tool, answer(loss.clone()));
            assert!(r["isError"] == true && r["content"][0]["text"].as_str().unwrap().contains(says), "{name} {loss}: {r}");
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), lossy, "{name}: nothing is written");
        let r = call(tool, answer(json!(true)));
        assert_eq!(r["isError"], false, "{name}: {r}");
        assert_ne!(std::fs::read_to_string(&path).unwrap(), lossy, "{name}: the file is replaced");
    }
    // `save_file` also takes the list of the files whose loss is accepted, and refuses any other.
    let path = tmp(&dir, "list.svg");
    std::fs::write(&path, &lossy).unwrap();
    let mut h = Headless::new();
    text(&call_tool(&mut h, "open_file", &json!({"path": path})));
    let source = vectorcraft_engine::cmd::fileio::lossy_source(h.session.doc().unwrap(), &json!({})).unwrap();
    let accepted = source.lost(&path).unwrap().file;
    let r = call_tool(&mut h, "save_file", &json!({"path": path, "acknowledgeLoss": [tmp(&dir, "other.svg")]}));
    assert!(r.is_error && r.content[0]["text"].as_str().unwrap().contains("pass acknowledgeLoss"), "{r:?}");
    let r = call_tool(&mut h, "save_file", &json!({"path": path, "acknowledgeLoss": [accepted, "list.svg"]}));
    assert!(r.is_error && r.content[0]["text"].as_str().unwrap().contains("absolute file paths"), "{r:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), lossy, "nothing is written");
    text(&call_tool(&mut h, "save_file", &json!({"path": path, "acknowledgeLoss": [accepted]})));
    assert_ne!(std::fs::read_to_string(&path).unwrap(), lossy, "the file is replaced");
    // A file that is not there needs no answer, and a wrong one is still an error: a relative path or
    // too many paths, and for `export` any list, also in `options`.
    let new = tmp(&dir, "new.svg");
    let most = vectorcraft_engine::cmd::fileio::MAX_ACKNOWLEDGED;
    let too_many = vec![new.as_str(); most + 1];
    for (tool, args, says) in [
        ("save_file", json!({"path": new, "acknowledgeLoss": ["new.svg"]}), "absolute file paths"),
        ("save_file", json!({"path": new, "acknowledgeLoss": too_many}), "absolute file paths"),
        ("export", json!({"path": new, "acknowledgeLoss": [new]}), "must be true or false"),
        ("export", json!({"path": new, "options": {"acknowledgeLoss": "true"}}), "must be true or false"),
        ("export", json!({"path": new, "options": true}), "`options` must be an object"),
    ] {
        let r = call_tool(&mut two_boards(), tool, &args);
        assert!(r.is_error && r.content[0]["text"].as_str().unwrap().contains(says), "{tool}: {r:?}");
        assert!(!dir.file("new.svg").exists(), "{tool}: nothing is written");
    }
    text(&call_tool(&mut two_boards(), "save_file", &json!({"path": new, "acknowledgeLoss": vec![new.as_str(); most]})));
    assert!(dir.file("new.svg").exists(), "the longest list is accepted");
}

/// The schemas of `save_file` and `export` allow each kind of `acknowledgeLoss` that the tool takes.
#[test]
fn the_schemas_allow_every_answer_to_a_loss() {
    let tools = tool_definitions();
    for (tool, kinds) in [("save_file", &["boolean", "array", "null"][..]), ("export", &["boolean", "null"])] {
        let schema = &tools.iter().find(|t| t["name"] == tool).unwrap()["inputSchema"]["properties"]["acknowledgeLoss"];
        let allowed: Vec<_> = schema["anyOf"].as_array().unwrap().iter().map(|kind| kind["type"].as_str().unwrap()).collect();
        assert_eq!(allowed, kinds, "{tool}: {schema}");
    }
}

/// `export` passes `acknowledgeLoss` on for a raster format and for a selection too.
#[test]
fn export_passes_acknowledge_loss_for_rasters_and_selections() {
    let (addr, app) = recording_app();
    let mut remote = Remote::connect(&addr, "test").unwrap();
    for args in [
        json!({"format": "png", "acknowledgeLoss": true}),
        json!({"format": "png", "selection": true, "acknowledgeLoss": true}),
        json!({"format": "svg", "selection": true, "acknowledgeLoss": true, "options": {"acknowledgeLoss": false}}),
        json!({"format": "svg", "selection": true, "acknowledgeLoss": false, "options": {"acknowledgeLoss": true}}),
        json!({"format": "svg", "selection": true, "acknowledgeLoss": null, "options": {"acknowledgeLoss": true}}),
        json!({"format": "svg", "selection": true, "acknowledgeLoss": true, "options": null}),
    ] {
        assert!(!call_tool(&mut remote, "export", &args).is_error);
    }
    // A wrong value is refused here: nothing is sent to an app that may not check it.
    for (tool, args) in [
        ("save_file", json!({"path": "new.svg", "acknowledgeLoss": "true"})),
        ("export", json!({"format": "png", "acknowledgeLoss": "true"})),
        ("export", json!({"format": "svg", "selection": true, "options": {"acknowledgeLoss": 1}})),
    ] {
        let r = call_tool(&mut remote, tool, &args);
        assert!(r.is_error && r.content[0]["text"].as_str().unwrap().contains("`acknowledgeLoss` must be true"), "{tool} {args}: {r:?}");
    }
    drop(remote);
    let seen: Vec<Value> = app.join().unwrap().into_iter().map(|m| m["params"].clone()).collect();
    let want = [
        ("document.export", "png", true),
        ("document.exportSelection", "png", true),
        ("document.exportSelection", "svg", true),
        ("document.exportSelection", "svg", false),
        ("document.exportSelection", "svg", true),
        ("document.exportSelection", "svg", true),
    ]
    .map(|(command, format, acknowledge_loss)| json!({"command": command, "params": {"format": format, "acknowledgeLoss": acknowledge_loss}}));
    assert_eq!(seen, want);
}

/// The app is asked to write the file before it replies (`wait`), even with Background Save on, so a
/// save that fails is the call's error; a headless session always does, and is sent no `wait`.
#[test]
fn save_file_waits_for_the_file_in_the_app() {
    struct Recording {
        ui: bool,
        seen: Vec<(String, Value)>,
    }
    impl Backend for Recording {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            self.seen.push((method.to_string(), params));
            if self.ui { Err("Saving a.vectorcraft failed: disk full".into()) } else { Ok(json!({})) }
        }
        fn has_ui(&self) -> bool {
            self.ui
        }
        fn describe(&self) -> String {
            "recording".into()
        }
    }
    for ui in [true, false] {
        let mut b = Recording { ui, seen: vec![] };
        let r = call_tool(&mut b, "save_file", &json!({"path": "/out/a.vectorcraft"}));
        assert_eq!(r.is_error, ui, "the app's error is the call's: {r:?}");
        let [(method, params)] = &b.seen[..] else { panic!("one call: {:?}", b.seen) };
        assert_eq!(method, "app.save");
        // The tool sends the app the path made absolute (on Windows, against the current drive), and
        // a headless session the path as given.
        let path = if ui { std::path::absolute("/out/a.vectorcraft").unwrap().to_string_lossy().into_owned() } else { "/out/a.vectorcraft".into() };
        let mut want = json!({"path": path});
        if ui {
            want["wait"] = json!(true);
        }
        assert_eq!(params, &want, "has_ui: {ui}");
    }
}

#[test]
fn readonly_save_file_keeps_the_stable_error_prefix() {
    struct Refused(bool);
    impl Backend for Refused {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            assert_eq!(method, "app.save");
            assert_eq!(params.get("wait").and_then(Value::as_bool), self.0.then_some(true));
            Err(vectorcraft_engine::EngineError::ReadOnlyLocation("Poster.svg: injected refusal".into()).to_string())
        }
        fn has_ui(&self) -> bool {
            self.0
        }
        fn describe(&self) -> String {
            "injected save refusal".into()
        }
    }
    for desktop in [false, true] {
        let r = call_tool(&mut Refused(desktop), "save_file", &json!({}));
        assert!(r.is_error);
        assert_eq!(r.content[0]["text"], "save_file: READ_ONLY_LOCATION: Poster.svg: injected refusal");
    }
}

#[test]
fn save_file_and_export_keep_another_programs_version_of_the_file() {
    let dir = TempFolder::new("fileio-changed");
    let own = tmp(&dir, "own.svg");
    let mut h = Headless::new();
    h.call("engine.execute", json!({"command": "file.new", "params": {"width": 50, "height": 50}})).unwrap();
    let saved = call_tool(&mut h, "save_file", &json!({"path": own}));
    assert!(!saved.is_error, "{saved:?}");
    std::fs::write(&own, "another program's version").unwrap();
    for (tool, args) in [("save_file", json!({})), ("export", json!({"path": own}))] {
        let r = call_tool(&mut h, tool, &args);
        let text = r.content[0]["text"].as_str().unwrap_or_default();
        assert!(r.is_error && text.contains(vectorcraft_engine::CHANGED_ON_DISK), "{tool}: {text}");
    }
    assert_eq!(std::fs::read_to_string(&own).unwrap(), "another program's version");
}

fn pdf_pages(pdf: &[u8]) -> usize {
    let mut h = Headless::new();
    h.call("engine.execute", json!({"command": "document.open", "params": {"name": "p.pdf", "dataBase64": vectorcraft_format::base64_encode(pdf)}}))
        .unwrap();
    h.session.doc().unwrap().doc.artboards.len()
}

/// Issue #421 over MCP: RGB greys switched to CMYK with `grays: "black"` print on the black plate
/// only, in the document and in the exported PDF.
#[test]
fn document_color_mode_puts_rgb_greys_on_the_black_plate() {
    let dir = TempFolder::new("fileio-greys");
    let svg = tmp(&dir, "greys.svg");
    std::fs::write(
        &svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="200pt" height="50pt" viewBox="0 0 200 50">
<rect x="0" y="0" width="50" height="50" fill="#000000"/><rect x="50" y="0" width="50" height="50" fill="#333333"/>
<rect x="100" y="0" width="50" height="50" fill="#808080"/><rect x="150" y="0" width="50" height="50" fill="#e6e6e6"/>
</svg>"##,
    )
    .unwrap();
    let want = [1.0, 0.8, 0.498, 0.098];
    let k_only = |h: &Headless| -> Vec<f32> {
        let mut ks = vec![];
        for l in &h.session.doc().unwrap().doc.layers {
            l.walk(&mut |n| {
                if n.children().is_none()
                    && let Some(c) = n.appearance.fill_paint().color()
                {
                    let v = serde_json::to_value(c).unwrap();
                    assert!(v["model"] == "cmyk" && v["c"] == 0.0 && v["m"] == 0.0 && v["y"] == 0.0, "not K only: {v}");
                    ks.push(v["k"].as_f64().unwrap() as f32);
                }
            });
        }
        ks
    };
    let close = |ks: &[f32]| ks.len() == want.len() && ks.iter().zip(want).all(|(k, w)| (k - w).abs() < 0.005);
    let mut h = Headless::new();
    text(&call_tool(&mut h, "open_file", &json!({"path": svg})));
    let r = text(&call_tool(&mut h, "run_command", &json!({"command": "file.documentColorMode", "params": {"mode": "cmyk", "grays": "black"}})));
    assert_eq!(r["changed"], 4);
    let ks = k_only(&h);
    assert!(close(&ks), "{ks:?}");
    // The PDF carries the same inks (DeviceCMYK opens as CMYK).
    let pdf = text(&call_tool(&mut h, "export", &json!({"format": "pdf"})));
    let mut back = Headless::new();
    back.call("engine.execute", json!({"command": "document.open", "params": {"name": "greys.pdf", "dataBase64": pdf["dataBase64"]}})).unwrap();
    let ks = k_only(&back);
    assert!(close(&ks), "{ks:?}");
    // document.open takes the same option.
    let mut o = Headless::new();
    let r = call_tool(&mut o, "run_command", &json!({"command": "document.open", "params": {"path": svg, "colorMode": "cmyk", "grays": "black"}}));
    text(&r);
    let ks = k_only(&o);
    assert!(close(&ks), "{ks:?}");
    let bad = call_tool(&mut o, "run_command", &json!({"command": "file.documentColorMode", "params": {"mode": "rgb", "grays": "rich"}}));
    assert!(bad.is_error, "{bad:?}");
}

/// `open_file`'s `importer` reaches `document.open`: an SVG opens with the SVG reader without it,
/// and naming an importer that isn't installed is an error that names it.
#[test]
fn open_file_passes_the_importer_on() {
    let tools = tool_definitions();
    let open = tools.iter().find(|t| t["name"] == "open_file").unwrap();
    assert!(open["inputSchema"]["properties"].get("importer").is_some(), "{open}");
    let dir = TempFolder::new("fileio-importer");
    let svg = tmp(&dir, "importer.svg");
    std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="5" height="5"/></svg>"#).unwrap();
    let mut h = Headless::new();
    assert_eq!(text(&call_tool(&mut h, "open_file", &json!({"path": svg})))["format"], "svg");
    let r = call_tool(&mut h, "open_file", &json!({"path": svg, "importer": "plugin.test.mcp.absent"}));
    assert!(r.is_error && r.content[0]["text"].as_str().unwrap().contains("test.mcp.absent"), "{r:?}");
    assert_eq!(h.session.documents().len(), 1);
}

/// `open_file` sends `app.open` the importer's `params` with the importer.
#[test]
fn open_file_passes_the_importer_s_params_on() {
    struct Recording(Vec<(String, Value)>);
    impl Backend for Recording {
        fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
            self.0.push((method.to_string(), params));
            Ok(json!({}))
        }
        fn has_ui(&self) -> bool {
            false
        }
        fn describe(&self) -> String {
            "recording".into()
        }
    }
    let tools = tool_definitions();
    let open = tools.iter().find(|t| t["name"] == "open_file").unwrap();
    assert_eq!(open["inputSchema"]["properties"]["params"]["type"], "object", "{open}");
    let mut b = Recording(vec![]);
    let args = json!({"path": "/in/a.tup", "importer": "plugin.test.mcp.params", "params": {"density": 7}});
    assert!(!call_tool(&mut b, "open_file", &args).is_error);
    let [(method, params)] = &b.0[..] else { panic!("one call: {:?}", b.0) };
    assert_eq!(method, "app.open");
    assert_eq!(params, &args);
}

/// `open_file` on a picture answers its object id as `imageId` without selecting it, so
/// `image.info` can take `imageId` directly.
#[test]
fn open_file_on_a_picture_returns_image_id() {
    let dir = TempFolder::new("fileio-image-id");
    let png = tmp(&dir, "pic.png");
    let raw =
        craft_image_codecs::Image::from_raw(4, 3, craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, vec![200u8; 4 * 3 * 3])
            .unwrap();
    let bytes = craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    std::fs::write(&png, bytes).unwrap();
    let mut h = Headless::new();
    let opened = text(&call_tool(&mut h, "open_file", &json!({"path": png})));
    assert_eq!(opened["format"], "png", "{opened}");
    let image_id = opened["imageId"].as_u64().expect("imageId in open_file reply");
    assert!(h.session.doc().unwrap().selection.objects.is_empty(), "selection stays empty");
    let info = text(&call_tool(&mut h, "run_command", &json!({"command": "image.info", "params": {"id": image_id}})));
    assert_eq!((info["id"].as_u64(), info["pixelWidth"].as_u64(), info["pixelHeight"].as_u64()), (Some(image_id), Some(4), Some(3)));
}
