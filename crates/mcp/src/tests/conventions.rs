use crate::{Backend, Headless, Server, tool_definitions};
use serde_json::{Value, json};

fn rpc(s: &mut Server, method: &str, params: Value) -> Value {
    s.handle(json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})).unwrap()
}
fn call(s: &mut Server, name: &str, arguments: Value) -> Value {
    let r = rpc(s, "tools/call", json!({"name":name,"arguments":arguments}));
    assert!(r.get("error").is_none(), "{r}");
    r["result"].clone()
}
fn payload(r: &Value) -> Value {
    serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn conventions_catalog_and_strict_keys() {
    let mut s = Server::new(Box::new(Headless::with_document()));
    let tools = tool_definitions();
    for name in [
        "command_list",
        "command_run",
        "command_batch",
        "doc_inspect",
        "render_preview",
        "ui_inspect",
        "ui_screenshot",
        "list_commands",
        "run_command",
    ] {
        assert!(tools.iter().any(|t| t["name"] == name), "missing {name}");
    }
    for t in tools {
        for hint in ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"] {
            assert!(t["annotations"][hint].is_boolean(), "{t}");
        }
        let r = rpc(&mut s, "tools/call", json!({"name":t["name"],"arguments":{"typo":1}}));
        assert_eq!(r["error"]["code"], -32602, "{r}");
    }
    assert_eq!(rpc(&mut s, "ping", json!({}))["result"], json!({}));
}

/// #2173: the command listings take `query` (as `filter`), a `menu` filter, and `brief`, which
/// leaves out the long params text, so the catalogue fits a client's output limit.
#[test]
fn command_listings_take_query_menu_and_brief() {
    let mut s = Server::new(Box::new(Headless::with_document()));
    let ids = |v: &Value| v.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let by_filter = payload(&call(&mut s, "command_list", json!({"filter":"rectangle"})));
    let by_query = payload(&call(&mut s, "command_list", json!({"query":"rectangle"})));
    assert!(ids(&by_filter).contains(&"shape.rectangle".to_string()));
    assert_eq!(by_filter, by_query);
    // `menu` keeps the commands under that menu path.
    let path_menu = payload(&call(&mut s, "command_list", json!({"menu":"object > path"})));
    assert!(ids(&path_menu).contains(&"object.path.addAnchorPoints".to_string()), "{path_menu}");
    for c in path_menu.as_array().unwrap() {
        let menu: Vec<&str> = c["menu"].as_array().unwrap().iter().map(|m| m.as_str().unwrap()).collect();
        assert_eq!(menu.get(..2), Some(&["Object", "Path"][..]), "{c}");
    }
    // `brief` drops the params text and the schemas, and nothing else.
    let full = payload(&call(&mut s, "command_list", json!({})));
    let brief = payload(&call(&mut s, "command_list", json!({"brief":true})));
    assert_eq!(ids(&full), ids(&brief));
    assert!(full.as_array().unwrap().iter().any(|c| c.get("params").is_some()));
    assert!(full.as_array().unwrap().iter().any(|c| c.get("inputSchema").is_some()));
    assert!(
        brief
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c.get("params").is_none() && c.get("schema").is_none() && c.get("inputSchema").is_none() && c.get("label").is_some())
    );
    assert!(brief.to_string().len() * 2 < full.to_string().len(), "brief is much shorter");
    // The other listing takes them too.
    let r = payload(&call(&mut s, "list_commands", json!({"query":"rectangle","brief":true,"menu":""})));
    assert_eq!(ids(&r["commands"]), ids(&by_filter));
}

#[test]
fn direct_engine_commands_and_mcp_listings_share_the_catalogue_filters() {
    let mut h = Headless::with_document();
    let full = h.call("engine.commands", json!({})).unwrap();
    assert_eq!(h.call("engine.commands", json!({"filter": "", "query": "", "menu": "", "brief": false})).unwrap(), full);
    assert_eq!(h.call("engine.commands", json!({"filter": "vc-11818-no-such-command"})).unwrap(), json!([]));

    let options = json!({"filter": "", "query": "Add Anchor Points", "menu": "OBJECT > PATH", "brief": true});
    let picked = h.call("engine.commands", options.clone()).unwrap();
    let rows = picked.as_array().unwrap();
    assert!(rows.iter().any(|row| row["id"] == "object.path.addAnchorPoints"));
    assert!(rows.iter().all(|row| row.get("params").is_none() && row.get("schema").is_none() && row.get("inputSchema").is_none()));

    let enabled = h.call("engine.commands", json!({"enabledOnly": true})).unwrap();
    assert!(enabled.as_array().unwrap().len() < full.as_array().unwrap().len());
    assert!(enabled.as_array().unwrap().iter().all(|row| row["enabled"] != false));

    let mut server = Server::new(Box::new(h));
    let wrapped = payload(&call(&mut server, "list_commands", options));
    assert_eq!(wrapped, json!({"count": rows.len(), "commands": picked}));
    assert_eq!(payload(&call(&mut server, "command_list", json!({"enabled_only": true}))), enabled);
}

#[path = "../../../apischema/src/conformance.rs"]
mod conformance;

/// Both listings give a command with a parameter schema an `inputSchema` with an object root,
/// which follows the 2020-12 rules, and the filters select the same commands as before.
#[test]
fn command_listings_carry_input_schemas() {
    let mut s = Server::new(Box::new(Headless::with_document()));
    let list = payload(&call(&mut s, "list_commands", json!({"filter":"view.saved"})));
    let bare = payload(&call(&mut s, "command_list", json!({"filter":"view.saved"})));
    assert_eq!(list["commands"], bare);
    assert_eq!(list["count"], bare.as_array().unwrap().len());
    let commands = bare.as_array().unwrap();
    let with_input: Vec<&Value> = commands.iter().filter(|c| c.get("inputSchema").is_some()).collect();
    assert!(with_input.len() >= 3, "{bare}");
    for c in with_input {
        let input = &c["inputSchema"];
        assert_eq!(input["type"], "object", "{c}");
        conformance::check_schema(input, c["id"].as_str().unwrap()).unwrap_or_else(|e| panic!("{e}\n{input:#}"));
        assert!(!conformance::instance_valid(input, &Value::Null));
        assert_eq!(conformance::instance_valid(&c["schema"], &Value::Null), c["schema"]["type"] != "object", "{c}");
    }
    let saved_list = commands.iter().find(|c| c["id"] == "view.saved.list").unwrap();
    assert_eq!(saved_list["schema"]["type"], json!(["object", "null"]));
    assert_eq!(saved_list["inputSchema"]["type"], "object");
    // A command without a schema lists neither.
    let new = payload(&call(&mut s, "command_list", json!({"filter":"file.new","enabled_only":true})));
    let new = new.as_array().unwrap().iter().find(|c| c["id"] == "file.new").unwrap().clone();
    assert!(new.get("schema").is_none() && new.get("inputSchema").is_none(), "{new}");
    // `brief`, `menu` and the enabled filter select the same ids with and without the schemas.
    let ids = |v: &Value| v.as_array().unwrap().iter().map(|c| c["id"].clone()).collect::<Vec<_>>();
    let view = payload(&call(&mut s, "list_commands", json!({"menu":"view","enabledOnly":true})));
    let view_brief = payload(&call(&mut s, "list_commands", json!({"menu":"view","enabledOnly":true,"brief":true})));
    assert_eq!(ids(&view["commands"]), ids(&view_brief["commands"]));
    assert_eq!(view["count"], view_brief["count"]);
    assert!(view_brief["commands"].as_array().unwrap().iter().all(|c| c.get("inputSchema").is_none() && c.get("schema").is_none()));
}

#[test]
fn conventions_commands_batch_and_bounded_preview() {
    let mut s = Server::new(Box::new(Headless::with_document()));
    let list = call(&mut s, "command_list", json!({"filter":"shape.rectangle","enabled_only":true}));
    assert_eq!(list["isError"], false, "{list}");
    assert!(payload(&list).as_array().unwrap().iter().any(|c| c["id"] == "shape.rectangle"));
    let steps = json!([{"id":"shape.rectangle","params":{"x":10,"y":20,"width":30,"height":40}}, {"id":"no.such.command"}, {"id":"shape.rectangle","params":{"x":0,"y":0,"width":20,"height":20}}]);
    for (stop, total) in [(true, 2), (false, 3)] {
        let r = call(&mut s, "command_batch", json!({"steps":steps,"stop_on_error":stop}));
        assert_eq!(r["isError"], true, "{r}");
        let p = payload(&r);
        assert_eq!(p["results"].as_array().unwrap().len(), total);
        assert_eq!(p["failed"], 1);
        assert_eq!(p["completed"], total - 1);
    }
    // atomic: the whole batch is one undo step, named by `label` (#1163).
    let undo_steps = |s: &mut Server| payload(&call(s, "doc_inspect", json!({"depth":0})))["history"].as_array().map_or(0, Vec::len);
    let before = undo_steps(&mut s);
    let two = json!([{"id":"shape.rectangle","params":{"x":0,"y":0,"width":5,"height":5}}, {"id":"shape.ellipse","params":{"x":9,"y":0,"width":5,"height":5}}]);
    let r = call(&mut s, "command_batch", json!({"steps":two,"atomic":true,"label":"Agent build"}));
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(undo_steps(&mut s), before + 1);
    assert_eq!(payload(&call(&mut s, "run_command", json!({"command":"edit.undo"})))["undone"], "Agent build");
    assert_eq!(undo_steps(&mut s), before);
    for bad in [json!({"steps":two,"label":"x"}), json!({"steps":two,"atomic":"yes"}), json!({"steps":two,"atomic":true,"label":""})] {
        assert_eq!(call(&mut s, "command_batch", bad.clone())["isError"], true, "{bad}");
    }
    let before = call(&mut s, "doc_inspect", json!({}));
    let r = call(&mut s, "render_preview", json!({"max_side":64}));
    assert_eq!(r["isError"], false, "{r}");
    let png = vectorcraft_format::base64_decode(r["content"][0]["data"].as_str().unwrap()).unwrap();
    let img = craft_image_codecs::decode(&png).unwrap();
    assert!(img.width() <= 64 && img.height() <= 64);
    assert_eq!(before, call(&mut s, "doc_inspect", json!({})));
    for max in [json!(0), json!(4097), json!("64"), json!(64.5)] {
        assert_eq!(call(&mut s, "render_preview", json!({"max_side":max}))["isError"], true);
    }
    // Another artboard, three times wider than tall, previews by its index (#1163). Both numbers can have a zero fraction.
    let r = call(&mut s, "run_command", json!({"command":"artboard.new","params":{"x":2000,"y":0,"width":300,"height":100}}));
    assert_eq!(r["isError"], false, "{r}");
    for args in [json!({"max_side":60,"artboard":1}), json!({"max_side":60.0,"artboard":1.0})] {
        let r = call(&mut s, "render_preview", args);
        assert_eq!(r["isError"], false, "{r}");
        let png = vectorcraft_format::base64_decode(r["content"][0]["data"].as_str().unwrap()).unwrap();
        let img = craft_image_codecs::decode(&png).unwrap();
        assert_eq!((img.width(), img.height()), (60, 20));
    }
    for board in [json!(2), json!(-1), json!("1"), json!(0.5)] {
        assert_eq!(call(&mut s, "render_preview", json!({"artboard":board}))["isError"], true, "{board}");
    }
    for name in ["ui_inspect", "ui_screenshot"] {
        assert_eq!(call(&mut s, name, json!({}))["isError"], true);
    }
}

/// `render_preview` and `screenshot` draw the artboard pixel for pixel as a PNG export on white
/// does: two rectangles that meet at x 40.3 and a diagonal edge. `render_preview` with the default
/// `max_side`, which is larger than the artboard, returns the export's size.
#[test]
fn render_preview_and_screenshot_match_a_png_export_on_white() {
    let mut s = Server::new(Box::new(Headless::with_document()));
    assert_eq!(call(&mut s, "run_command", json!({"command":"file.new","params":{"width":120,"height":80}}))["isError"], false);
    for (x, w, fill) in [(0.0, 40.3, "#204080"), (40.3, 49.7, "#e0a020")] {
        let r = call(&mut s, "draw_shape", json!({"shape":"rectangle","x":x,"y":10,"width":w,"height":50,"fill":fill}));
        assert_eq!(r["isError"], false, "{r}");
    }
    let r = call(&mut s, "draw_path", json!({"points":[[10,75],[110,5],[115,30]],"closed":true,"fill":"#30a050"}));
    assert_eq!(r["isError"], false, "{r}");
    let pixels = |b64: &str| {
        let decoded = craft_image_codecs::decode(&vectorcraft_format::base64_decode(b64).unwrap()).unwrap();
        image::RgbaImage::from_raw(decoded.width(), decoded.height(), decoded.to_rgba8()).unwrap()
    };
    let export = payload(&call(&mut s, "run_command", json!({"command":"document.export","params":{"format":"png","background":"white"}})));
    let export = pixels(export["dataBase64"].as_str().unwrap());
    assert_eq!(export.dimensions(), (120, 80));
    for (name, args) in [("render_preview", json!({"max_side":120})), ("render_preview", json!({})), ("screenshot", json!({}))] {
        let r = call(&mut s, name, args);
        assert_eq!(r["isError"], false, "{name}: {r}");
        let img = pixels(r["content"][0]["data"].as_str().unwrap());
        assert_eq!(img.dimensions(), export.dimensions(), "{name}");
        let differ = img.pixels().zip(export.pixels()).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "{name}: {differ} pixels differ from the export");
    }
}

/// An atomic `command_batch` that starts with `file.new` makes the edits after it one undo step in
/// the new document, with or without a document open before it, and also when a later step fails.
#[test]
fn an_atomic_batch_is_one_undo_step_in_a_document_it_creates() {
    let mut steps = vec![
        json!({"id":"file.new","params":{"width":200,"height":100}}),
        json!({"id":"shape.rectangle","params":{"x":0,"y":0,"width":5,"height":5}}),
        json!({"id":"shape.ellipse","params":{"x":9,"y":0,"width":5,"height":5}}),
    ];
    for fail in [false, true] {
        if fail {
            steps.push(json!({"id":"no.such.command"}));
        }
        for backend in [Headless::new(), Headless::with_document()] {
            let mut s = Server::new(Box::new(backend));
            let r = call(&mut s, "command_batch", json!({"steps":steps,"atomic":true,"label":"Job"}));
            assert_eq!(r["isError"], fail, "{r}");
            let p = payload(&r);
            assert_eq!((p["completed"].clone(), p["failed"].clone()), (json!(3), json!(u8::from(fail))), "{r}");
            assert_eq!(payload(&call(&mut s, "doc_inspect", json!({"depth":0})))["history"], json!(["Job"]));
        }
    }
}

/// In an atomic `command_batch`, the edits made in a document that was open before the batch and
/// that a step switches to are undo steps of their own, and the edits in the document active when
/// the batch began are one undo step, also when they come before and after the switch.
#[test]
fn an_atomic_batch_groups_no_edits_in_a_document_it_switches_to() {
    let mut s = Server::new(Box::new(Headless::with_document()));
    let r = call(&mut s, "command_run", json!({"id":"file.new","params":{"width":200,"height":100}}));
    assert_eq!(r["isError"], false, "{r}");
    let rect = json!({"x":0,"y":0,"width":5,"height":5});
    let steps = json!([
        {"id":"shape.rectangle","params":rect},
        {"id":"document.activate","params":{"index":0}},
        {"id":"shape.rectangle","params":rect},
        {"id":"shape.ellipse","params":rect},
        {"id":"document.activate","params":{"index":1}},
        {"id":"shape.ellipse","params":rect},
    ]);
    let r = call(&mut s, "command_batch", json!({"steps":steps,"atomic":true,"label":"Job"}));
    assert_eq!((r["isError"].clone(), payload(&r)["completed"].clone()), (json!(false), json!(6)), "{r}");
    let history = |s: &mut Server| payload(&call(s, "doc_inspect", json!({"depth":0})))["history"].clone();
    assert_eq!(history(&mut s), json!(["Job"]));
    call(&mut s, "command_run", json!({"id":"document.activate","params":{"index":0}}));
    assert_eq!(history(&mut s).as_array().map(Vec::len), Some(2), "{}", history(&mut s));
}

struct Panics;
impl Backend for Panics {
    fn call(&mut self, _: &str, _: Value) -> Result<Value, String> {
        panic!("backend bug")
    }
    fn has_ui(&self) -> bool {
        false
    }
    fn describe(&self) -> String {
        "test".into()
    }
}
/// An app whose window capture is a 1200 × 800 PNG.
struct Window(Vec<u8>);
impl Backend for Window {
    fn call(&mut self, method: &str, _: Value) -> Result<Value, String> {
        match method {
            "ui.screenshot" => Ok(json!({"pngBase64": vectorcraft_format::base64_encode(&self.0), "width": 1200, "height": 800})),
            _ => Err(format!("unexpected {method}")),
        }
    }
    fn has_ui(&self) -> bool {
        true
    }
    fn describe(&self) -> String {
        "window".into()
    }
}

/// `ui_screenshot` and `screenshot {window: true}` take `max_side`, which scales the returned
/// image down to it and reports the capture's own size; without it the capture comes back as sent.
#[test]
fn window_captures_take_max_side() {
    let mut data = Vec::with_capacity(1200 * 800 * 4);
    for y in 0..800 {
        for x in 0..1200 {
            data.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 90, 255]);
        }
    }
    let raw =
        craft_image_codecs::Image::from_raw(1200, 800, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, data).unwrap();
    let capture = craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let mut s = Server::new(Box::new(Window(capture.clone())));
    let image_of = |r: &Value| vectorcraft_format::base64_decode(r["content"][0]["data"].as_str().unwrap()).unwrap();
    let info = |r: &Value| -> Value { serde_json::from_str(r["content"][1]["text"].as_str().unwrap()).unwrap() };
    for (name, mut args) in [("ui_screenshot", json!({})), ("screenshot", json!({"window": true}))] {
        let r = call(&mut s, name, args.clone());
        assert_eq!(r["isError"], false, "{name}: {r}");
        assert_eq!(image_of(&r), capture, "{name}: the capture as sent");
        assert!(info(&r).get("capturedWidth").is_none(), "{name}: {r}");
        args["max_side"] = json!(300);
        let r = call(&mut s, name, args.clone());
        assert_eq!(r["isError"], false, "{name}: {r}");
        let img = craft_image_codecs::decode(&image_of(&r)).unwrap();
        assert_eq!((img.width(), img.height()), (300, 200), "{name}");
        let i = info(&r);
        assert_eq!((i["width"].clone(), i["height"].clone()), (json!(300), json!(200)), "{name}: {i}");
        assert_eq!((i["capturedWidth"].clone(), i["capturedHeight"].clone()), (json!(1200), json!(800)), "{name}: {i}");
        args["max_side"] = json!(300.0);
        let r = call(&mut s, name, args.clone());
        assert_eq!(r["isError"], false, "{name}: {r}");
        let img = craft_image_codecs::decode(&image_of(&r)).unwrap();
        assert_eq!((img.width(), img.height()), (300, 200), "{name}");
        // A capture that already fits comes back as sent.
        args["max_side"] = json!(4096);
        let r = call(&mut s, name, args.clone());
        assert_eq!(image_of(&r), capture, "{name}");
        assert_eq!(info(&r)["capturedWidth"], 1200, "{name}");
        for bad in [json!(0), json!(4097), json!("300"), json!(1.5)] {
            args["max_side"] = bad.clone();
            assert_eq!(call(&mut s, name, args.clone())["isError"], true, "{name}: {bad}");
        }
    }
    // An artboard render is sized with `scale`.
    let r = call(&mut s, "screenshot", json!({"max_side": 300}));
    assert_eq!(r["isError"], true, "{r}");
    assert!(r["content"][0]["text"].as_str().unwrap().contains("`scale`"), "{r}");
}

/// An app whose window capture is `png`, keeping the params of each `ui.screenshot` it is sent.
struct SeenWindow {
    png: Vec<u8>,
    sent: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
}
impl Backend for SeenWindow {
    fn call(&mut self, method: &str, p: Value) -> Result<Value, String> {
        if method != "ui.screenshot" {
            return Err(format!("unexpected {method}"));
        }
        self.sent.lock().unwrap().push(p);
        Ok(json!({"pngBase64": vectorcraft_format::base64_encode(&self.png), "width": 1, "height": 1}))
    }
    fn has_ui(&self) -> bool {
        true
    }
    fn describe(&self) -> String {
        "window".into()
    }
}

/// `ui_screenshot` and `screenshot {window: true}` pass `viewport` on to `ui.screenshot`, and send none when it is
/// omitted. A `viewport` that is not a string, or one given to an artboard render, is an error and captures nothing.
#[test]
fn window_captures_pass_the_viewport_on() {
    let raw =
        craft_image_codecs::Image::from_raw(1, 1, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![0; 4]).unwrap();
    let png = craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut s = Server::new(Box::new(SeenWindow { png, sent: sent.clone() }));
    let last = || sent.lock().unwrap().last().cloned();
    for (name, args) in [("ui_screenshot", json!({})), ("screenshot", json!({"window": true}))] {
        let r = call(&mut s, name, args.clone());
        assert_eq!(r["isError"], false, "{name}: {r}");
        assert!(last().is_some_and(|p| p.get("viewport").is_none()), "{name}: {:?}", last());
        let mut with = args.clone();
        with["viewport"] = json!("swatches");
        let r = call(&mut s, name, with);
        assert_eq!(r["isError"], false, "{name}: {r}");
        assert_eq!(last().map(|p| p["viewport"].clone()), Some(json!("swatches")), "{name}");
        let count = sent.lock().unwrap().len();
        for value in [json!(null), json!(2), json!(false), json!([]), json!({})] {
            let mut bad = args.clone();
            bad["viewport"] = value;
            let r = call(&mut s, name, bad);
            assert_eq!(r["isError"], true, "{name}: {r}");
            assert!(r["content"][0]["text"].as_str().unwrap().contains("`viewport`"), "{name}: {r}");
            assert_eq!(sent.lock().unwrap().len(), count, "{name}: nothing is captured");
        }
    }
    let count = sent.lock().unwrap().len();
    let r = call(&mut s, "screenshot", json!({"viewport": "preferences"}));
    assert_eq!(r["isError"], true, "{r}");
    assert!(r["content"][0]["text"].as_str().unwrap().contains("`window: true`"), "{r}");
    assert_eq!(sent.lock().unwrap().len(), count, "nothing is captured");
}

/// The path an app from before `ui.screenshot {data}` was sent, with the mode of the folder holding
/// it on unix (`None` elsewhere).
type SeenPaths = std::sync::Arc<std::sync::Mutex<Vec<(String, Option<u32>)>>>;

/// An app from before `ui.screenshot {data}`: it writes `png` (nothing when `None`) to the `path`
/// it is sent, keeps the path in `seen` and answers `reply`. A capture without a path is answered
/// with its size alone.
struct OldWindow {
    png: Option<Vec<u8>>,
    reply: Result<Value, String>,
    seen: SeenPaths,
    sent: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
}
impl Backend for OldWindow {
    fn call(&mut self, method: &str, p: Value) -> Result<Value, String> {
        if method != "ui.screenshot" {
            return Err(format!("unexpected {method}"));
        }
        self.sent.lock().unwrap().push(p.clone());
        // Without a path it ignores `data` and sends the size alone.
        let Some(path) = p["path"].as_str().map(str::to_owned) else { return Ok(json!({"width": 2, "height": 1})) };
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt as _;
            std::path::Path::new(&path).parent().and_then(|d| std::fs::metadata(d).ok()).map(|m| m.permissions().mode() & 0o777)
        };
        #[cfg(not(unix))]
        let mode = None;
        self.seen.lock().unwrap().push((path.clone(), mode));
        if let Some(png) = &self.png {
            std::fs::write(&path, png).map_err(|e| format!("{path}: {e}"))?;
        }
        self.reply.clone()
    }
    fn has_ui(&self) -> bool {
        true
    }
    fn describe(&self) -> String {
        "old window".into()
    }
}

/// An app without `ui.screenshot {data}` writes the window capture to a file in a new folder of its
/// own inside the system's temporary folder (owner-only on unix), never to a fixed name in the
/// shared folder itself. The folder is removed after the capture is read, and also when the app
/// fails after writing it or the file can't be read. Both capture attempts keep the selected viewport.
#[test]
fn an_old_app_captures_the_window_in_a_new_private_folder() {
    let temp = std::env::temp_dir();
    let png = b"window capture".to_vec();
    let size = json!({"width": 2, "height": 1});
    let mut folders = Vec::new();
    for viewport in [None, Some("preferences")] {
        for (written, reply, ok) in [
            (Some(png.clone()), Ok(size.clone()), true),
            (Some(png.clone()), Ok(size.clone()), true),
            (Some(png.clone()), Err("the capture failed".to_string()), false),
            (None, Ok(size.clone()), false),
        ] {
            let seen = SeenPaths::default();
            let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut s = Server::new(Box::new(OldWindow { png: written, reply, seen: seen.clone(), sent: sent.clone() }));
            let mut args = json!({"window": true});
            if let Some(viewport) = viewport {
                args["viewport"] = json!(viewport);
            }
            let r = call(&mut s, "screenshot", args);
            let sent = sent.lock().unwrap();
            assert_eq!(sent.len(), 2, "the inline attempt and the file fallback");
            for params in sent.iter() {
                assert_eq!(params.get("viewport").and_then(Value::as_str), viewport, "{params}");
            }
            assert_eq!(r["isError"], !ok, "{r}");
            if ok {
                assert_eq!(vectorcraft_format::base64_decode(r["content"][0]["data"].as_str().unwrap()).unwrap(), png, "{r}");
            }
            let seen = seen.lock().unwrap().clone();
            let [(path, mode)] = seen.as_slice() else { panic!("one capture: {seen:?}") };
            let dir = std::path::Path::new(path).parent().unwrap().to_path_buf();
            assert_eq!(dir.parent(), Some(temp.as_path()), "{path} is in a folder of its own inside {}", temp.display());
            assert!(!dir.exists(), "{} is removed", dir.display());
            if cfg!(unix) {
                assert_eq!(*mode, Some(0o700), "{path}");
            }
            folders.push(dir);
        }
    }
    folders.sort();
    folders.dedup();
    assert_eq!(folders.len(), 8, "each capture has a new folder: {folders:?}");
}

/// Each tool with another name for the same call names it in its description.
#[test]
fn alias_tools_name_their_pair() {
    let tools = tool_definitions();
    let description = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap()["description"].as_str().unwrap().to_string();
    let names = |text: &str, name: &str| text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|word| word == name);
    for (a, b) in [
        ("command_list", "list_commands"),
        ("command_run", "run_command"),
        ("doc_inspect", "inspect_document"),
        ("ui_inspect", "inspect_ui"),
        ("ui_screenshot", "screenshot"),
        ("undo", "redo"),
    ] {
        assert!(names(&description(a), b), "{a} names {b}: {}", description(a));
        assert!(names(&description(b), a), "{b} names {a}: {}", description(b));
    }
    assert!(description("ui_screenshot").contains("window:true"));
}

/// answer_dialog's description gives the save-changes answers that docs/mcp.md gives: Don't Save
/// sets `choice` and confirms in one call, and `applyToAll` answers every waiting document. Both say
/// that an app older than 0.24.0 gets the answer in a second request.
#[test]
fn answer_dialog_describes_the_save_changes_answers() {
    let tools = tool_definitions();
    let description = tools.iter().find(|t| t["name"] == "answer_dialog").unwrap()["description"].as_str().unwrap().to_string();
    for snippet in [
        "app.quit, file.close or file.closeAll",
        r#"{set:[{field:"choice",value:"dontSave"}],action:"confirm"}"#,
        r#"{field:"applyToAll",value:true}"#,
    ] {
        assert!(description.contains(snippet), "answer_dialog's description is missing {snippet}: {description}");
    }
    assert!(!description.contains("discard"), "the save-changes dialog takes choice, not discard: {description}");
    let docs = include_str!("../../../../docs/mcp.md");
    let row = docs.lines().find(|l| l.starts_with("| `answer_dialog` |")).unwrap();
    for (name, text) in [("the description", description.as_str()), ("docs/mcp.md", row)] {
        for snippet in ["older than 0.24.0 ignores", "whichever dialog is open when it arrives"] {
            assert!(text.contains(snippet), "{name} is missing {snippet}: {text}");
        }
    }
}

#[test]
fn conventions_tool_panics_are_tool_errors() {
    let mut s = Server::new(Box::new(Panics));
    let r = call(&mut s, "list_commands", json!({}));
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("backend bug"));
    assert_eq!(rpc(&mut s, "ping", json!({}))["result"], json!({}));
}

#[test]
fn conventions_resources_and_versioned_results() {
    let mut s = Server::new(Box::new(Headless::with_document()));
    let modern = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28"});
    for (method, extra, ttl) in [
        ("tools/list", json!({}), 600_000),
        ("resources/list", json!({}), 600_000),
        ("resources/templates/list", json!({}), 600_000),
        ("prompts/list", json!({}), 600_000),
        ("resources/read", json!({"uri":"vectorcraft://document"}), 0),
        ("resources/read", json!({"uri":"vectorcraft://commands"}), 0),
    ] {
        let legacy = rpc(&mut s, method, extra.clone());
        assert!(legacy["result"].is_object(), "{legacy}");
        assert!(legacy["result"].get("resultType").is_none());
        let mut params = extra.clone();
        params["_meta"] = modern.clone();
        let r = rpc(&mut s, method, params);
        assert_eq!(r["result"]["resultType"], "complete", "{r}");
        assert_eq!(r["result"]["ttlMs"], ttl);
        assert_eq!(r["result"]["cacheScope"], "private");
        let mut stripped = r["result"].clone();
        for key in ["resultType", "ttlMs", "cacheScope"] {
            stripped.as_object_mut().unwrap().remove(key);
        }
        assert_eq!(stripped, legacy["result"]);
        assert!(rpc(&mut s, method, extra)["result"].get("resultType").is_none());
    }
    let r = rpc(&mut s, "resources/list", json!({}));
    assert!(r["result"]["resources"].as_array().unwrap().iter().any(|r| r["uri"] == "vectorcraft://commands"));
    let commands = rpc(&mut s, "resources/read", json!({"uri":"vectorcraft://commands"}));
    let commands: Value = serde_json::from_str(commands["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(commands, payload(&call(&mut s, "command_list", json!({}))));
    assert_eq!(rpc(&mut s, "initialize", json!({"protocolVersion":"2026-07-28"}))["result"]["protocolVersion"], "2026-07-28");
    assert_eq!(rpc(&mut s, "tools/list", json!({}))["result"]["resultType"], "complete");
    rpc(&mut s, "initialize", json!({"protocolVersion":"2025-06-18"}));
    assert!(rpc(&mut s, "tools/list", json!({}))["result"].get("resultType").is_none());
}

/// #785: a batch step can use an earlier step's result (`"$N.path"`); a reference to nothing
/// fails that step.
#[test]
fn batch_steps_refer_to_earlier_results() {
    let mut s = Server::new(Box::new(Headless::with_document()));
    let steps = json!([
        {"id":"text.create","params":{"x":10,"y":60,"text":"plain and bold words","size":30}},
        {"id":"shape.rectangle","params":{"x":0,"y":0,"width":20,"height":20}},
        {"id":"text.setRangeStyle","params":{"id":"$0.id","start":10,"end":14,"style":"Bold"}},
        {"id":"text.setRangeStyle","params":{"id":"$9.id","start":0,"end":1,"style":"Bold"}}
    ]);
    let r = call(&mut s, "command_batch", json!({"steps":steps,"stop_on_error":false}));
    let p = payload(&r);
    assert_eq!((p["completed"].clone(), p["failed"].clone()), (json!(3), json!(1)), "{p}");
    assert_eq!(p["results"][2]["result"]["id"], p["results"][0]["result"]["id"], "the text, not the selected rectangle");
    assert!(p["results"][3]["error"].as_str().unwrap().contains("$9.id"), "{p}");
}
