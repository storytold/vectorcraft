//! Heavy plug-in filters in the app ([`crate::plugin_runs`]): installing one asks first, its dialog
//! has no Preview, and it runs off the UI thread, its result applied as one undo step once it is
//! done, unless the document changed meanwhile. Cancel stops it; its progress window shows it. A
//! light filter that reports its progress runs there too.

use std::sync::Arc;

use craft::host::{Host, ManualJobs};
use craft::ui::dialog::DialogId;
use egui_kittest::Harness;
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_plugins::{registry, wat as tpl};
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::plugins::{approve, window};
use crate::dialogs::plugin::InstallPrompt;
use crate::i18n::LangExt as _;
use crate::{VectorcraftApp, dialogs, export_progress, plugin_runs};

include!("../tests/support/tests/plugin_runs.rs");

/// A real document filter held between launch and completion by the test job queue.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn filter_waiting_for_fonts() -> (VectorcraftApp, Arc<ManualJobs>) {
    let mut app = app();
    let jobs = start_held_filter(&mut app);
    (app, jobs)
}

/// Starts the filter of [`filter_waiting_for_fonts`] on the active document of `app`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn start_held_filter(app: &mut VectorcraftApp) -> Arc<ManualJobs> {
    app.session.allow_plugin_grants_from_requests();
    let jobs = hold_jobs(app);
    let id = "test.ui.heavy.fonts";
    install(app, id, 1, "{}");
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    assert!(plugin_runs::any_running(app));
    jobs
}

/// Releases the button [`press`] holds.
fn release(app: &mut VectorcraftApp) {
    point(app, vectorcraft_tools::PointerKind::Up, 80.0);
    assert!(!crate::canvas::press_in_progress(app), "the press ended");
}

/// Whether the install question is open.
fn asking(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|d| d.with(|host| host.is_open::<InstallPrompt>()))
}

/// Install Plug-in asks before it installs a filter that asks for a heavy budget, and OK installs
/// it; File › Open of the `.wasm` asks too, and Cancel installs nothing.
#[test]
fn installing_a_heavy_filter_asks_first() {
    let mut h = window(app());
    let id = "test.ui.heavy.install";
    let bytes = heavy(id, 1, "{}");
    let r = h.state_mut().run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": "route.wasm"})).unwrap();
    assert_eq!(r["pending"], dialogs::plugin::INSTALL_KIND);
    frame(&mut h);
    assert!(asking(h.state()));
    let pending = h.state().pending_plugin_install.as_ref().unwrap();
    assert_eq!(pending.message, format!("Install “Test {id}”, which asks for a heavy budget?"));
    assert!(pending.detail.contains("up to 5 minutes and do 20 times the work"), "{}", pending.detail);
    assert!(registry::get(id).is_none(), "not before the user agrees");
    approve(&mut h);
    frame(&mut h);
    assert_eq!(registry::get(id).map(|p| p.manifest().name.clone()), Some(format!("Test {id}")));
    assert_eq!(h.state().ui.status, format!("Installed plug-in Test {id}"));
    // File › Open of the .wasm asks too, and Cancel installs nothing.
    registry::remove(id);
    crate::io::open_bytes(h.state_mut(), "route.wasm", &bytes, None).unwrap();
    frame(&mut h);
    assert!(asking(h.state()));
    answer(&mut h, false);
    assert!(registry::get(id).is_none());
    assert!(h.state().pending_plugin_install.is_none());
}

/// Install Plug-in asks before it installs an exporter that asks for a heavy budget, and states an
/// export's terms, not a filter's: each export, ten times an export's work, and no background run.
#[test]
fn installing_a_heavy_exporter_states_the_export_terms() {
    let mut h = window(app());
    let id = "test.ui.heavy.exporter";
    let manifest = tpl::exporter(id, r#"["tuh"]"#, "{}").replace(r#""kind":"exporter""#, r#""kind":"exporter","budget":"heavy""#);
    let bytes = wat::parse_str(tpl::spinning(&manifest, 1, r#"{"dataBase64":""}"#)).unwrap();
    let r = h.state_mut().run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": "stitch.wasm"})).unwrap();
    assert_eq!(r["pending"], dialogs::plugin::INSTALL_KIND);
    frame(&mut h);
    assert!(asking(h.state()));
    let detail = h.state().pending_plugin_install.as_ref().unwrap().detail.clone();
    assert!(detail.to_lowercase().contains("each export") && detail.contains("10 times"), "{detail}");
    assert!(!detail.contains("runs in the background"), "a filter's terms: {detail}");
    answer(&mut h, false);
    assert!(registry::get(id).is_none());
}

/// The heavy-budget question gives the filter's ID and file SHA-256, and also the manifest's own
/// name when the name it asks with is a translation.
#[test]
fn the_heavy_budget_question_shows_the_id_hash_and_manifest_name() {
    let mut h = window(app());
    let id = "test.ui.heavy.translated";
    let manifest =
        format!(r#"{{"id":"{id}","name":"Route","version":"1","kind":"filter","budget":"heavy","translations":{{"de":{{"name":"Fräsen"}}}}}}"#);
    let bytes = wat::parse_str(tpl::spinning(&manifest, 1, r#"{"objects":[]}"#)).unwrap();
    let hash = vectorcraft_plugins::permissions::sha256_hex(&bytes);
    let data = vectorcraft_format::base64_encode(&bytes);
    let ask = |h: &mut Harness<'static, VectorcraftApp>, lang: &str| {
        crate::i18n::set_current(crate::i18n::Lang::from_code(lang).unwrap());
        let r = h.state_mut().run("ui.installPlugin", json!({ "dataBase64": data }));
        let pending = h.state().pending_plugin_install.as_ref().map(|p| (p.message.clone(), p.detail.clone()));
        crate::i18n::set_current(crate::i18n::Lang::EN);
        frame(h);
        answer(h, false);
        assert_eq!(r.unwrap()["pending"], dialogs::plugin::INSTALL_KIND);
        pending.unwrap()
    };
    let (message, detail) = ask(&mut h, "de");
    assert!(message.contains("Fräsen") && !message.contains("Route"), "{message}");
    for shown in [id, "Route", hash.as_str()] {
        assert!(detail.contains(shown), "{shown}: {detail}");
    }
    let (message, detail) = ask(&mut h, "en");
    assert_eq!(message, "Install “Route”, which asks for a heavy budget?");
    assert!(detail.starts_with(&format!("ID: {id}\nFile SHA-256: {hash}\n\n")), "no second name line: {detail}");
    assert!(registry::get(id).is_none());
}

/// A filter that finishes while a tool is pressed waits for the release, then applies as one undo step.
#[test]
fn a_finished_filter_waits_until_the_press_is_released() {
    let mut app = app();
    let jobs = hold_jobs(&mut app);
    let id = "test.ui.heavy.press";
    install(&mut app, id, 1, "{}");
    let undo = app.session.doc().unwrap().history.undo.len();
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    press(&mut app);
    jobs.run_all();
    // The second frame finds the output the first one kept.
    for _ in 0..2 {
        plugin_runs::poll(&mut app);
        assert_eq!(app.plugin_runs.running.len(), 1, "it waits for the release: {}", app.ui.status);
    }
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "nothing applied during the press");
    assert!(app.session.tool_busy() && app.session.pointer_held(), "the press goes on");
    release(&mut app);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "{}", app.ui.status);
    assert_eq!(st.history.undo.last().unwrap().label, format!("Test {id}"));
}

/// Opens a native file with one line of type in `family`, which is then selected → the type's id.
#[cfg(not(target_arch = "wasm32"))]
fn open_type(app: &mut VectorcraftApp, family: &str) -> vectorcraft_doc::NodeId {
    use vectorcraft_doc::{CharStyle, Document, Node, NodeKind, TextObject};
    let mut doc = Document::new(300.0, 200.0);
    let layer = doc.layers[0].id;
    let text = TextObject::point((20.0, 60.0).into(), "Wide words", CharStyle { font_family: family.into(), ..Default::default() });
    let id = doc.alloc_id();
    doc.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
    let file = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&doc));
    app.session.execute("document.open", &json!({"name": "type.vectorcraft", "dataBase64": file})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.session.doc().unwrap().selection.objects[0]
}

/// A heavy filter `id` that is given type and returns the object `text` with a path beside it. The path's
/// name says whether the input had the bounds `b`.
#[cfg(not(target_arch = "wasm32"))]
fn telling_bounds(id: &str, text: vectorcraft_doc::NodeId, b: craft_geom::Rect) -> Vec<u8> {
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","budget":"heavy","api":2,"permissions":["doc.read","doc.write"],"inputs":["type"]}}"#
    );
    let path = serde_json::from_str::<serde_json::Value>(TRIANGLE).unwrap()["objects"][0]["path"].clone();
    let output = |name: &str| json!({"objects": [{"id": text.0}, {"path": path, "name": name}]}).to_string();
    let given = format!(r#""bounds":{}"#, json!([b.x0, b.y0, b.x1, b.y1]));
    wat::parse_str(tpl::when_given_else(&manifest, tpl::Given::Params, &given, &output("These bounds"), &output("Other bounds"))).unwrap()
}

/// Runs the plug-in of the run that computes in `app` and applies its output, as the frames do, which lay
/// type out in new fonts first → the names of the objects it made.
#[cfg(not(target_arch = "wasm32"))]
fn finish_held_filter(app: &mut VectorcraftApp, jobs: &ManualJobs) -> Vec<String> {
    app.session.poll_fonts();
    assert_eq!(jobs.run_all(), 1, "{}", app.ui.status);
    plugin_runs::poll(app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), 1, "{}", app.ui.status);
    st.selection.objects.iter().filter_map(|id| st.doc.node(*id)?.name.clone()).collect()
}

/// A filter that computes in the background, without holding the documents, keeps the undo group of a control client open.
/// The group ends a minute after the filter.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_undo_group_stays_open_while_a_filter_runs_in_the_background() {
    if !crate::testing::in_own_process("tests::plugin_runs::an_undo_group_stays_open_while_a_filter_runs_in_the_background") {
        return;
    }
    let (mut app, jobs) = filter_waiting_for_fonts();
    let ctx = crate::testing::ui_context();
    app.run("edit.undoGroup.begin", json!({"owner": "client"})).unwrap();
    assert!(!plugin_runs::holds_documents(&app), "the filter computes apart from the documents");
    for now in [0.0, 100.0] {
        app.now_override = Some(now);
        app.run_control(&ctx);
        assert_eq!(app.session.undo_group_owner(), Some("client"), "{now}: the filter runs");
    }
    jobs.run_all();
    plugin_runs::poll(&mut app);
    assert!(!plugin_runs::any_pending(&app), "the filter ended: {}", app.ui.status);
    for (now, owner) in [(159.0, Some("client")), (160.0, None)] {
        app.now_override = Some(now);
        app.run_control(&ctx);
        assert_eq!(app.session.undo_group_owner(), owner, "{now}");
    }
}

/// A filter started while the installed fonts are still being read waits for them when its document has
/// type. The plug-in is then given the type laid out in them, and its output applies. On a document
/// without type it starts at once, and its output applies after the fonts were read too.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_filter_started_during_the_font_scan_applies_after_it() {
    use vectorcraft_text::{FontDb, FontWait, test_fonts};
    if !crate::testing::in_own_process("tests::plugin_runs::a_filter_started_during_the_font_scan_applies_after_it") {
        return;
    }
    const FAMILY: &str = "Late Filter Sans";
    let id = "test.ui.heavy.scan";
    let dir = vectorcraft_testkit::TempDir::new("filter-font-scan");
    let font = test_fonts::named_copy(true, (FAMILY, "Regular", "Version 1.000", "LateFilterSans-Regular")).unwrap();
    std::fs::write(dir.join("Late.ttf"), font).unwrap();
    let held = test_fonts::hold_global_scan(vec![dir.to_path_buf()]).expect("no font has been looked up yet");
    let _window = FontWait::default().not_waiting().enter();

    // The font is a copy of the bundled Inter, so type in it ends with the bounds it has in Inter.
    let mut inter = app();
    let text = open_type(&mut inter, "Inter");
    let wasm = telling_bounds(id, text, inter.session.doc().unwrap().doc.bounds_of(&[text], false).unwrap());

    let mut plain = app();
    let plain_jobs = start_held_filter(&mut plain);
    assert_eq!(plain_jobs.waiting(), 1, "nothing in the document waits for the fonts");
    let mut early = app();
    let early_jobs = hold_jobs(&mut early);
    let approved = json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "allowHeavy": true, "grant": ["doc.read", "doc.write"]});
    early.run("plugin.install", approved).unwrap();
    open_type(&mut early, FAMILY);
    early.run("plugin.dialog", json!({"id": id})).unwrap();
    plugin_runs::poll(&mut early);
    assert_eq!((early.plugin_runs.running.len(), early_jobs.waiting()), (1, 0), "{}", early.ui.status);
    assert_eq!(plugin_runs::shown(&early).unwrap().step, "Loading fonts…");
    assert_eq!(plugin_runs::inspect(&early)[0]["waitsForFonts"], true);
    assert!(!early.fonts_held(), "the run that waits for the fonts keeps them from the document");
    let (tx, rx) = std::sync::mpsc::channel();
    let mut late = crate::testing::windowed(app()).with_control(rx);
    let late_jobs = hold_jobs(&mut late);
    open_type(&mut late, FAMILY);
    plugin_runs::start(&mut late, json!({"id": id})).unwrap();
    assert_eq!(plugin_runs::inspect(&late)[0]["waitsForFonts"], true);
    assert!(late.session.awaits_fonts());
    let ctx = late.ui_ctx.clone().unwrap();
    let (request, reply) = craft::automation::ControlRequest::new("engine.execute", json!({"command": "plugin.cancelRuns"}));
    tx.send(request).unwrap();
    late.menus.set_behind(false);
    late.run_control(&ctx);
    let answer = reply.try_recv().unwrap();
    assert_eq!(answer["result"]["cancelled"], 1, "{answer}");
    assert!(late.plugin_runs.running.is_empty());
    assert_eq!(late_jobs.waiting(), 0);
    assert!(!FontDb::global().installed_fonts_ready(), "the scan is still held");

    drop(held);
    FontDb::global().wait_for_installed();
    finish_held_filter(&mut plain, &plain_jobs);
    plugin_runs::poll(&mut early);
    assert_eq!(plugin_runs::inspect(&early)[0]["waitsForFonts"], false, "{}", early.ui.status);
    assert_eq!(finish_held_filter(&mut early, &early_jobs), ["These bounds"]);
    // One that starts before a frame has laid the type out in the new fonts.
    assert!(late.session.type_out_of_date());
    plugin_runs::start(&mut late, json!({"id": id})).unwrap();
    assert_eq!(finish_held_filter(&mut late, &late_jobs), ["These bounds"]);
}

/// An app whose heavy filter `id` waits to start: its document has type laid out in earlier fonts, and the
/// Dimension tool, which waits for its second point, keeps it so.
fn waiting_filter(id: &str) -> (VectorcraftApp, Arc<ManualJobs>) {
    let mut app = crate::testing::windowed(app());
    let jobs = hold_jobs(&mut app);
    install(&mut app, id, 1, "{}");
    app.run("text.create", json!({"x": 20, "y": 120, "text": "Type"})).unwrap();
    hold_type_layout(&mut app);
    plugin_runs::start(&mut app, json!({"id": id, "ids": []})).unwrap();
    assert_still_waits(&mut app, &jobs, "started");
    (app, jobs)
}

/// Keeps type from being laid out while the Dimension tool waits for its second point.
fn hold_type_layout(app: &mut VectorcraftApp) {
    app.select_tool("dimension");
    for kind in [PointerKind::Down, PointerKind::Up] {
        point(app, kind, 20.0);
    }
    assert!(app.session.tool_busy(), "the first point waits for the second");
    app.session.doc().unwrap().doc.type_measured.set(u64::MAX);
}

/// Checks that the filter of [`waiting_filter`] still waits after another frame, and that no window takes the
/// input that ends the wait.
fn assert_still_waits(app: &mut VectorcraftApp, jobs: &ManualJobs, when: &str) {
    plugin_runs::poll(app);
    assert_eq!((app.plugin_runs.running.len(), jobs.waiting()), (1, 0), "{when}: {}", app.ui.status);
    assert!(plugin_runs::shown(app).is_none(), "{when}");
}

/// A filter that waits for type to be laid out starts once it is, with no press held and no dialog open.
#[test]
fn a_filter_waits_while_its_type_cannot_be_laid_out() {
    let id = "test.ui.heavy.layout";
    let (mut app, jobs) = waiting_filter(id);
    point(&mut app, PointerKind::Down, 80.0);
    assert_still_waits(&mut app, &jobs, "the second point is pressed");
    release(&mut app);
    assert_still_waits(&mut app, &jobs, "the tool waits for its next click");
    open_dialog(&app);
    app.select_tool("selection");
    assert_still_waits(&mut app, &jobs, "a dialog is open");
    answer_open(&mut app, true);
    plugin_runs::poll(&mut app);
    assert_eq!(plugin_runs::shown(&app).map(|window| window.step).as_deref(), Some("The plug-in is computing…"), "{}", app.ui.status);
    assert_eq!(jobs.run_all(), 1);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, format!("Test {id}"), "{}", app.ui.status);
}

/// Cancel, and any change of what it was started on, end the wait of a filter that has not started, and the
/// plug-in does not run.
#[test]
fn a_filter_that_waits_ends_with_cancel_or_a_change() {
    /// What a change is called, what makes it, and what the status bar shows after it.
    type Change<'a> = (&'a str, fn(&mut VectorcraftApp), &'a str);
    /// Typing whose text is not in the document yet, which leaves the document as it was.
    fn type_ahead(app: &mut VectorcraftApp) {
        let before = app.session.doc().unwrap().revision_but_for_type();
        app.select_tool("type");
        app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
        app.session.tool_text("B", vectorcraft_engine::ViewInfo::default()).unwrap();
        super::synthetic::unapply_typing(app);
        assert!(vectorcraft_engine::cmd::plugin::unapplied_typing(&app.session));
        assert_eq!(app.session.doc().unwrap().revision_but_for_type(), before);
    }
    let id = "test.ui.heavy.waitends";
    let changed = format!("“Test {id}” stopped: the document or the plug-in changed meanwhile: run it again");
    let canceled = vectorcraft_engine::EngineError::Cancelled.to_string();
    let changes: [Change; _] = [
        ("Cancel", |app| assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap()["cancelled"], 1), &canceled),
        ("another selection", |app| app.session.select(|_, selection| selection.set(vec![])).unwrap(), &changed),
        ("typing", type_ahead, &changed),
    ];
    for (change, make, status) in changes {
        let (mut app, jobs) = waiting_filter(id);
        make(&mut app);
        let doc = app.session.doc().unwrap().doc.clone();
        plugin_runs::poll(&mut app);
        assert!(app.plugin_runs.running.is_empty(), "{change}");
        assert_eq!((jobs.waiting(), app.ui.status.as_str()), (0, status), "{change}");
        assert_eq!(app.session.doc().unwrap().doc, doc, "{change}: nothing else changed");
    }
}

/// Installs filter `id`, which is given the type in `scope`, may call `commands` and returns `output`.
fn install_type_filter(app: &mut VectorcraftApp, id: &str, scope: &str, commands: &[&str], output: &str) {
    let mut may = vec!["doc.read", "doc.write"];
    if !commands.is_empty() {
        may.push("commands");
    }
    let mut manifest =
        json!({"id": id, "name": format!("Test {id}"), "kind": "filter", "api": 7, "permissions": may, "inputs": ["type"], "inputScope": scope});
    if !commands.is_empty() {
        manifest["commandAllowlist"] = json!(commands);
    }
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest.to_string(), output)).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": may})).unwrap();
}

/// The text that frame `id` shows.
fn shown_text(app: &VectorcraftApp, id: vectorcraft_doc::NodeId) -> String {
    let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(id).unwrap().kind else { panic!("{id:?} must be type") };
    text.plain_text()
}

/// Makes two threaded frames of type in `family`, the second on a layer of its own when `apart`, with the Type
/// tool's caret at the end of the first → the frames. Once [`add_wide_font`] added the font, laying the type out in
/// it moves the caret to the second frame.
fn caret_at_the_end_of_a_frame(app: &mut VectorcraftApp, family: &str, apart: bool) -> [vectorcraft_doc::NodeId; 2] {
    app.session.prefs.placeholder_text = false;
    let frame = |app: &mut VectorcraftApp, x: u32, height: u32, text: &str| {
        let p = json!({"x": x, "y": 10, "text": text, "font": family, "size": 12, "area": {"width": 150, "height": height}});
        vectorcraft_doc::NodeId(app.run("text.create", p).unwrap()["id"].as_u64().unwrap())
    };
    let first = frame(app, 10, 60, &"word ".repeat(80));
    if apart {
        app.run("layer.new", json!({"top": true})).unwrap();
    }
    let last = frame(app, 300, 400, "");
    app.run("text.thread.add", json!({"from": first.0, "to": last.0})).unwrap();
    app.run("select.set", json!({"ids": [first.0]})).unwrap();
    app.select_tool("type");
    let end = shown_text(app, first).len();
    app.session.set_tool_option("textSelection", &json!({"editing": first.0, "start": end, "end": end}));
    [first, last]
}

/// Adds the font `family`, whose glyphs are wider than those of the font that stands in for it, as another window
/// that downloaded it does. The next frame lays type out in it.
fn add_wide_font(family: &str) {
    use vectorcraft_text::{FontDb, test_fonts};
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let font = test_fonts::named_copy(true, (family, "Regular", "Version 1.000", &postscript)).unwrap();
    assert_eq!(FontDb::global().add_font(font), 1);
    Session::new().execute("text.rescanFonts", &json!({})).unwrap();
}

/// A filter on the active layer does not start when laying type out in new fonts moves the Type tool's caret
/// to another layer, nor does its worker on the web.
#[test]
fn a_filter_does_not_start_once_its_caret_moved_to_another_layer() {
    if !crate::testing::in_own_process("tests::plugin_runs::a_filter_does_not_start_once_its_caret_moved_to_another_layer") {
        return;
    }
    let id = "test.ui.caretlayer";
    for (family, web) in [("Filter Caret Sans", false), ("Filter Web Caret Sans", true)] {
        let (mut app, fake) = if web { web_app() } else { (app(), Fake::default()) };
        let jobs = hold_jobs(&mut app);
        install_type_filter(&mut app, id, "activeLayer", &[], r#"{"objects":[]}"#);
        let [_, last] = caret_at_the_end_of_a_frame(&mut app, family, true);

        add_wide_font(family);
        let refused = plugin_runs::start(&mut app, json!({"id": id})).unwrap_err();
        assert_eq!(refused, format!("“Test {id}” stopped: the document or the plug-in changed meanwhile: run it again"), "{family}");
        assert_eq!(app.session.tool_options()["editing"], last.0, "{family}");
        assert_eq!((app.plugin_runs.running.len(), jobs.waiting(), fake.started.borrow().len()), (0, 0, 0), "{family}");
        assert!(registry::remove(id));
    }
}

/// If the measured input exceeds the memory budget, the waiting run reports the error without
/// starting a job or editing the document.
#[test]
fn a_waiting_filter_reports_a_preparation_error_after_layout() {
    use vectorcraft_doc::{NodeId, NodeKind};
    use vectorcraft_engine::cmd::plugin::FilterRun;
    use vectorcraft_plugins::permissions::{Grant, GrantToken};
    use vectorcraft_plugins::{Limits, Plugin};

    let id = "test.ui.heavy.layoutbudget";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","budget":"heavy","api":2,"permissions":["doc.read","doc.write"],"inputs":["type"]}}"#
    );
    let module = wat::parse_str(tpl::module(&manifest, tpl::ECHO, "", 1)).unwrap();
    let plugin = Plugin::load(&module, Limits { max_memory_bytes: 1 << 16, ..Default::default() }).unwrap();
    let capacity = plugin.max_input_bytes();
    registry::grant(GrantToken::after_engine_approval(Grant {
        id: id.into(),
        hash: plugin.hash().to_string(),
        permissions: plugin.manifest().permissions(),
    }));
    registry::install(plugin).unwrap();

    let mut app = crate::testing::windowed(app());
    let jobs = hold_jobs(&mut app);
    let made = app.run("text.create", json!({"x": 20, "y": 120, "size": 13.7, "text": "Type"})).unwrap();
    let text = NodeId(made["id"].as_u64().unwrap());
    hold_type_layout(&mut app);
    let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    let node = doc.node_mut(text).unwrap();
    let NodeKind::Text(t) = &mut node.kind else { panic!("text.create must make type") };
    t.cached_bounds = Some(craft_geom::Rect::new(20.0, 110.0, 40.0, 120.0));
    node.name = Some(String::new());
    let params = json!({"id": id, "ids": [text.0]});
    let run = FilterRun::prepare(&app.session, &params).unwrap();
    // The name leaves no space for longer bounds. The object is given without its runs and paragraphs, and the
    // budget counts a comma before it and `truncated` as `false`, which are two bytes more than it is given in.
    let mut input: serde_json::Value = serde_json::from_slice(run.input()).unwrap();
    input["objects"][0]["text"]["runs"] = json!([]);
    input["objects"][0]["text"]["paragraphs"] = json!([]);
    input["objects"][0]["truncated"] = json!(true);
    let most = capacity - 2;
    let padding = most - serde_json::to_vec(&input).unwrap().len() - run.params().len();
    Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).node_mut(text).unwrap().name = Some("n".repeat(padding));
    let run = FilterRun::prepare(&app.session, &params).unwrap();
    assert_eq!(run.input().len() + run.params().len(), most);

    plugin_runs::start(&mut app, params).unwrap();
    assert_still_waits(&mut app, &jobs, "started");
    let before = app.session.with_layout_now(|s| s.doc().unwrap().doc.clone());
    let undo = app.session.doc().unwrap().history.undo.len();
    app.select_tool("selection");
    plugin_runs::poll(&mut app);

    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(jobs.waiting(), 0);
    assert!(app.ui.status.contains(&format!("“Test {id}” failed:")), "{}", app.ui.status);
    assert!(app.ui.status.contains("memory budget"), "{}", app.ui.status);
    assert_eq!(app.session.doc().unwrap().doc, before);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
    assert!(registry::remove(id));
}

/// The type that the first worker was given: the ID and the text of each object.
fn given_type(fake: &Fake) -> Vec<(serde_json::Value, String)> {
    use vectorcraft_plugins::worker::ToWorker;
    let input = fake.worker(0).sent.borrow().iter().find_map(|message| match ToWorker::decode(message) {
        Some(ToWorker::Run { input, .. }) => serde_json::from_slice::<serde_json::Value>(&input).ok(),
        _ => None,
    });
    let input = input.expect("the worker is given the run");
    let text_of = |object: &serde_json::Value| -> String {
        object["text"]["runs"].as_array().unwrap().iter().map(|run| run["text"].as_str().unwrap()).collect()
    };
    input["objects"].as_array().unwrap().iter().map(|object| (object["id"].clone(), text_of(object))).collect()
}

/// The worker is given type laid out in the fonts the next frame draws with, and the frame of type that the
/// filter was started on, also when the Type tool's caret moves to the next frame with its character. The
/// worker of a filter that calls commands is given the same when the filter runs on the selection.
#[test]
fn on_the_web_a_filter_started_before_font_layout_applies_after_it() {
    if !crate::testing::in_own_process("tests::plugin_runs::on_the_web_a_filter_started_before_font_layout_applies_after_it") {
        return;
    }
    let id = "test.ui.web.fontlayout";
    let triangle = serde_json::from_str::<serde_json::Value>(TRIANGLE).unwrap()["objects"][0].clone();
    for (family, commands, params) in [
        ("Filter Web Sans", &[][..], json!({"id": id})),
        ("Filter Web Calls Sans", &["select.all"][..], json!({"id": id, "params": {}, "useSelection": true})),
    ] {
        let (mut app, fake) = web_app();
        let [first, last] = caret_at_the_end_of_a_frame(&mut app, family, false);
        install_type_filter(&mut app, id, "selection", commands, &json!({"objects": [{"id": first.0}, triangle]}).to_string());
        let (stood_in, undo) = (shown_text(&app, first), app.session.doc().unwrap().history.undo.len());
        add_wide_font(family);

        plugin_runs::start(&mut app, params).unwrap();
        assert_eq!(app.session.plugin_calls_open(), !commands.is_empty(), "{family}");
        assert_eq!(app.session.tool_options()["editing"], last.0, "{family}");
        app.session.poll_fonts();
        fake.ready(0);
        plugin_runs::poll(&mut app);
        let laid_out = shown_text(&app, first);
        assert!(laid_out.len() < stood_in.len(), "{family}: the frame shows {laid_out:?}, and showed {stood_in:?} before");
        assert_eq!(given_type(&fake), [(json!(first.0), laid_out)], "{family}");

        fake.serve(0);
        plugin_runs::poll(&mut app);
        assert!(app.plugin_runs.running.is_empty(), "{family}");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "{family}: {}", app.ui.status);
        assert!(registry::remove(id));
    }
}

/// A filter started over typing whose text is in the document applies while the typing is still open,
/// with no press held: waiting for the typing to end would drop its output.
#[test]
fn a_filter_started_over_applied_typing_applies_while_the_typing_is_open() {
    use vectorcraft_doc::{NodeId, NodeKind};
    use vectorcraft_engine::ViewInfo;
    let mut app = app();
    let jobs = hold_jobs(&mut app);
    let id = "test.ui.heavy.opentyping";
    install(&mut app, id, 1, "{}");
    let t = NodeId(app.run("text.create", json!({"x": 100, "y": 100, "text": "A", "size": 20})).unwrap()["id"].as_u64().unwrap());
    let v = ViewInfo::default();
    app.session.select_tool("type", v).unwrap();
    let b = app.session.doc().unwrap().doc.bounds_of(&[t], false).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, b.x1 - 1.0, b.center().y), v).unwrap();
    }
    app.session.tool_text("B", v).unwrap();
    plugin_runs::start(&mut app, json!({"id": id, "ids": []})).unwrap();
    assert!(app.session.in_interaction() && !crate::canvas::press_in_progress(&app), "the typing is open");
    jobs.run_all();
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.last().unwrap().label, format!("Test {id}"), "{}", app.ui.status);
    assert!(matches!(&st.doc.node(t).unwrap().kind, NodeKind::Text(x) if x.plain_text() == "AB"), "the typing is kept");
}

/// The progress window is the run's: headed by it, with Cancel and Continue in Background; Cancel
/// stops the run, which changes nothing, and the window goes.
#[test]
fn cancel_stops_a_heavy_filter_shown_in_its_progress_window() {
    let mut app = app();
    let id = "test.ui.heavy.cancel";
    // It would run for minutes.
    install(&mut app, id, 1 << 40, "{}");
    let doc = app.session.doc().unwrap().doc.clone();
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    let shown = plugin_runs::shown(&app).expect("the run's window");
    assert_eq!(shown.title, format!("Running “Test {id}”…"));
    assert_eq!((shown.cancel, shown.hide), ("plugin.cancelRuns", Some("plugin.hideRuns")));
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap()["cancelled"], 1);
    assert!(plugin_runs::shown(&app).is_none(), "a cancelled run isn't shown");
    finish_runs(&mut app);
    assert_eq!(app.session.doc().unwrap().doc, doc);
    assert_eq!(app.ui.status, vectorcraft_engine::EngineError::Cancelled.to_string());
}

/// Continue in Background closes the progress window while the run goes on; Cancel still stops it.
#[test]
fn continue_in_background_hides_the_progress_window() {
    let mut app = app();
    let id = "test.ui.heavy.hide";
    install(&mut app, id, 1 << 40, "{}");
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    assert!(plugin_runs::shown(&app).is_some());
    assert_eq!(app.run("plugin.hideRuns", json!({})).unwrap(), json!({"hidden": 1}));
    assert!(plugin_runs::shown(&app).is_none());
    assert!(app.plugin_runs.running.first().is_some_and(|r| r.hidden), "still running");
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap(), json!({"cancelled": 1}));
    finish_runs(&mut app);
    assert_eq!(app.ui.status, vectorcraft_engine::EngineError::Cancelled.to_string());
}

/// A heavy filter of plug-in API level 2 that reports its progress gets a bar in its progress window,
/// with the share it reported, clamped; Cancel makes its `vc_cancelled` return 1 and it stops,
/// changing nothing.
#[test]
fn a_filter_that_reports_progress_shows_a_bar_and_sees_cancel() {
    let mut app = app();
    let id = "test.ui.heavy.progress";
    let manifest =
        format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","budget":"heavy","api":2,"permissions":["doc.read","doc.write","progress"]}}"#);
    let first = "(call $vc_progress (i64.const 5000) (i64.const 1000)) (call $vc_progress (i64.const 250) (i64.const 1000))
        (block $stop (loop $l (br_if $stop (call $vc_cancelled)) (br $l)))";
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::reporting(&manifest, first, r#"{"objects":[]}"#)).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "allowHeavy": true, "grant": ["doc.read", "doc.write", "progress"]})).unwrap();
    let doc = app.session.doc().unwrap().doc.clone();
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    // Waits for the run's thread to report the share (a handshake: the thread never stops before
    // it is cancelled, and a run that ended ends the wait).
    vectorcraft_testkit::wait_until("the run's second report", || {
        plugin_runs::poll(&mut app);
        app.plugin_runs.running.first().is_none_or(|r| r.progress.counts() == (250, 1000))
    });
    assert_eq!(app.plugin_runs.running.first().map(|r| r.progress.counts()), Some((250, 1000)), "the second report, after the first was clamped");
    assert_eq!(plugin_runs::shown(&app).and_then(|s| s.fraction), Some(0.25));
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap()["cancelled"], 1);
    finish_runs(&mut app);
    assert_eq!(app.session.doc().unwrap().doc, doc);
    assert_eq!(app.ui.status, vectorcraft_engine::EngineError::Cancelled.to_string());
}

/// Starts a filter run in `app`, which has a window, that holds the documents as [`held_by_a_run`]'s does.
pub(crate) fn hold_documents(app: &mut VectorcraftApp) {
    vectorcraft_plugins::keep_modules(true);
    app.session.allow_plugin_grants_from_requests();
    app.services.plugin_workers = Some(Box::new(Fake::default()));
    hold(app);
}

/// A picture or an SVG file pasted into the page while a run holds the documents is refused, and a later Paste in
/// another document takes what was copied in the app instead of it.
#[test]
fn on_the_web_a_paste_refused_while_a_run_holds_the_documents_is_not_pasted_later() {
    use crate::tests_sysclip::{blue_png, host_paste, pasted};
    use vectorcraft_doc::NodeKind;
    use vectorcraft_engine::cmd::clipboard::{Flavour, PNG, SVG};

    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><circle r="5"/><circle cx="20" r="5"/></svg>"#;
    let mut kept = vec![];
    for (mime, data) in [(PNG, blue_png()), (SVG, svg.to_vec())] {
        let (mut app, fake) = web_app();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 20})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        hold(&mut app);
        let before = app.session.doc().unwrap().doc.clone();
        let ctx = app.ui_ctx.clone().unwrap();
        host_paste(&mut app, &ctx, Flavour { mime, data }, egui::Modifiers::COMMAND);
        assert_eq!(app.ui.status, vectorcraft_engine::EngineError::PluginBusy.to_string(), "{mime}");
        assert_eq!(app.session.doc().unwrap().doc, before, "{mime}: the refused paste changes nothing");
        fake.ready(0);
        for _ in 0..2 {
            plugin_runs::poll(&mut app);
            fake.serve(0);
        }
        plugin_runs::poll(&mut app);
        assert!(!plugin_runs::holds_documents(&app), "{mime}: the run ended");
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        let objects = pasted(&app);
        if !matches!(&objects[..], [rectangle] if matches!(rectangle.kind, NodeKind::Path { .. })) {
            kept.push((mime, objects.len()));
        }
    }
    assert!(kept.is_empty(), "a later Paste pasted the refused content: {kept:?}");
}

/// On the web, a filter whose worker answers while a tool is pressed waits for the release, past its
/// deadline too, then applies as one undo step.
#[test]
fn on_the_web_a_finished_filter_waits_until_the_press_is_released() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.press";
    install_light(&mut app, id, false, "{}", "");
    let undo = app.session.doc().unwrap().history.undo.len();
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    press(&mut app);
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    fake.clock.set(vectorcraft_plugins::Limits::default().wall_time_ms as f64 + plugin_runs::GRACE_MS);
    plugin_runs::poll(&mut app);
    assert_eq!(app.plugin_runs.running.len(), 1, "it waits for the release: {}", app.ui.status);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "nothing applied during the press");
    release(&mut app);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty());
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "{}", app.ui.status);
    assert_eq!(st.history.undo.last().unwrap().label, format!("Test {id}"));
}

#[test]
fn web_control_confirmation_reports_the_command_error_and_keeps_the_dialog() {
    let (mut app, _fake) = web_app();
    let (tx, rx) = std::sync::mpsc::channel();
    app = app.with_control(rx);
    let id = "test.ui.web.controlconfirmation";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read","doc.write"],"commands":[{{"id":"same","label":"Same","params":{{"size":{{"type":"number","min":1,"max":9,"default":3}}}}}}]}}"#
    );
    let module = tpl::when_given_else(&manifest, tpl::Given::Params, r#""size":3"#, r#"{"error":"Choose another size"}"#, TRIANGLE);
    let data = vectorcraft_format::base64_encode(&wat::parse_str(module).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": ["doc.read", "doc.write"]})).unwrap();
    assert!(dialogs::plugin::open_command(&mut app, &format!("plugin.{id}.same"), &serde_json::Value::Null));
    pump(&mut app);
    let dialog = open_id(&app).unwrap();
    let undo = app.session.doc().unwrap().history.undo.len();
    let ctx = app.ui_ctx.clone().unwrap();
    let confirm = |app: &mut VectorcraftApp, method: &str, params| {
        let (request, reply) = craft::automation::ControlRequest::new(method, params);
        tx.send(request).unwrap();
        app.run_control(&ctx);
        assert!(!app.ui.answering_control);
        assert!(matches!(reply.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        pump(app);
        app.poll_held();
        reply.try_recv().unwrap()
    };

    let error = confirm(&mut app, "ui.dialog.confirm", json!({"dialog": "top"}));
    assert_eq!(error["ok"], false, "{error}");
    assert!(error.to_string().contains("Choose another size"), "{error}");
    assert_eq!(open_id(&app), Some(dialog));
    let dialogs = app.dialogs().unwrap().with(|host| craft::automation::dialogs::inspect(host));
    assert_eq!(dialogs.as_array().unwrap().last().unwrap()["fields"]["size"].as_f64(), Some(3.0));
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);

    let success = confirm(&mut app, "ui.dialog.set", json!({"dialog": "top", "fields": [{"field": "size", "value": 4}], "action": "confirm"}));
    assert_eq!(success["ok"], true, "{success}");
    assert!(app.plugin_runs.running.is_empty());
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
}

/// A filter that calls commands runs in a worker that sends each call to the page: the page makes
/// it and answers, other commands wait, the progress window shows at once with Cancel only, and
/// the calls and the output are one undo step. Cancel during such a run undoes its calls.
#[test]
fn on_the_web_a_filter_that_calls_commands_holds_the_documents_until_it_ends() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.calls";
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"]}}"#);
    let imports = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "select.all")
  (data (i32.const 0x2100) "{}")"#;
    let first = "(drop (call $vc_call (i32.const 0x2000) (i32.const 10) (i32.const 0x2100) (i32.const 2)))";
    let wasm = wat::parse_str(tpl::with_imports(&manifest, imports, first, r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    let rect =
        |app: &mut VectorcraftApp, x: f64| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone();
    let (a, b) = (rect(&mut app, 10.0), rect(&mut app, 40.0));
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let undo = app.session.doc().unwrap().history.undo.len();
    let before = app.session.doc().unwrap().doc.clone();
    // Cancel while it waits for the worker: what its calls did is undone.
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert_eq!(app.session.doc().unwrap().selection.objects.len(), 2, "the page made the call");
    assert_eq!(app.run("plugin.cancelRuns", json!({})).unwrap()["cancelled"], 1);
    assert!(!app.session.plugin_calls_open());
    assert_eq!(app.session.doc().unwrap().doc, before);
    assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1);
    // Run to its end.
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    let e = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap_err();
    assert_eq!(e, vectorcraft_engine::EngineError::PluginBusy.to_string());
    let shown = plugin_runs::shown(&app).expect("the run's window");
    assert!(export_progress::now(&app) - shown.started >= export_progress::DELAY, "shown before the delay");
    assert_eq!((shown.cancel, shown.hide), ("plugin.cancelRuns", None), "with Cancel only");
    assert_eq!(app.run("plugin.hideRuns", json!({})).unwrap_err(), e, "only Cancel goes through");
    // The interaction it holds does not keep its own window away.
    assert!(app.session.in_interaction());
    let ctx = app.ui_ctx.clone().expect("a window");
    let mut draw = || crate::tests_labels::shapes_text(&crate::testing::part_frame(&mut app, &ctx, Default::default(), export_progress::show));
    draw(); // a new window measures itself unseen first
    let texts = draw();
    assert!(texts.contains("The plug-in is computing…") && texts.contains("Cancel"), "{texts}");
    fake.ready(1);
    plugin_runs::poll(&mut app);
    fake.serve(1);
    plugin_runs::poll(&mut app);
    fake.serve(1);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && !app.session.plugin_calls_open());
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "the call and the output are one undo step");
    let id_of = |v: &serde_json::Value| vectorcraft_doc::NodeId(v.as_u64().unwrap());
    assert!(st.doc.node(id_of(&a)).is_none() && st.doc.node(id_of(&b)).is_some());
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
}

/// A plug-in file opened on the web whose check in a worker fails is reported as File › Open
/// reports a file it can't open: in a dialog, as well as in the status bar.
#[test]
fn on_the_web_an_opened_module_that_fails_its_check_is_reported_in_a_dialog() {
    let (mut app, fake) = web_app();
    let bad_id = "test.ui.web.badopen";
    let traps = wat::parse_str(tpl::module(&tpl::manifest(bad_id, "filter", "{}"), tpl::ECHO, "(start $s) (func $s unreachable)", 1)).unwrap();
    crate::io::open_bytes_reporting(&mut app, "bad.wasm", &traps);
    assert!(none_open(&app), "nothing to report before the check ends");
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(registry::get(bad_id).is_none());
    assert!(app.ui.status.contains("trapped"), "{}", app.ui.status);
    assert!(!none_open(&app), "the failure is shown in a dialog");
}

/// A module checked on the web while a tool is pressed installs once the press is released, and the
/// dialog that reports an opened module's failed check opens only then. The failed check's worker
/// ends at once.
#[test]
fn on_the_web_an_install_check_that_ends_during_a_press_waits_for_the_release() {
    let (mut app, fake) = web_app();
    let (id, bad_id) = ("test.ui.web.pressinstall", "test.ui.web.pressbadopen");
    let good = wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), TRIANGLE)).unwrap();
    let traps = wat::parse_str(tpl::module(&tpl::manifest(bad_id, "filter", "{}"), tpl::ECHO, "(start $s) (func $s unreachable)", 1)).unwrap();
    app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&good)})).unwrap();
    crate::io::open_bytes_reporting(&mut app, "bad.wasm", &traps);
    press(&mut app);
    fake.ready(0);
    fake.ready(1);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    fake.serve(1);
    // As a command refused for want of a worker leaves it.
    let busy = plugin_runs::WORKERS_BUSY;
    app.status(busy);
    // The second frame finds the failure the first one kept.
    for _ in 0..2 {
        plugin_runs::poll(&mut app);
        assert!(registry::get(id).is_none(), "the install waits for the release");
        assert!(none_open(&app), "no dialog opens during the press");
        assert!(fake.worker(1).terminated.get(), "the failed check's worker ends");
        assert_ne!(app.ui.status, busy, "a worker is free");
    }
    // The failed check's worker no longer counts: every other one can start.
    for _ in 1..plugin_runs::MAX_WORKERS {
        app.run("ui.installPlugin", json!({"dataBase64": vectorcraft_format::base64_encode(&good)})).unwrap();
    }
    assert_eq!(fake.started.borrow().len(), plugin_runs::MAX_WORKERS + 1);
    app.status(busy);
    plugin_runs::poll(&mut app);
    assert_eq!(app.ui.status, busy, "every worker is taken again");
    release(&mut app);
    plugin_runs::poll(&mut app);
    assert!(registry::get(id).is_some(), "{}", app.ui.status);
    assert!(registry::get(bad_id).is_none());
    assert!(app.ui.status.contains("trapped"), "{}", app.ui.status);
    assert!(!none_open(&app), "the failure is shown in a dialog");
    registry::remove(id);
}

/// Two checked installs that both ask for approval ask one at a time: the second waits while the
/// first one's question is open.
#[test]
fn on_the_web_checked_installs_ask_one_at_a_time() {
    let (mut app, fake) = web_app();
    let module = |id: &str| {
        let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read"]}}"#);
        vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, TRIANGLE)).unwrap())
    };
    let (first, second) = ("test.ui.web.askfirst", "test.ui.web.asksecond");
    app.run("ui.installPlugin", json!({"dataBase64": module(first)})).unwrap();
    app.run("ui.installPlugin", json!({"dataBase64": module(second)})).unwrap();
    // Both answers come before the same frame.
    fake.ready(0);
    fake.ready(1);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    fake.serve(1);
    plugin_runs::poll(&mut app);
    let asks = |app: &VectorcraftApp| app.pending_plugin_install.as_ref().map(|p| p.message.clone()).unwrap_or_default();
    assert!(asks(&app).contains(first), "{}", asks(&app));
    plugin_runs::poll(&mut app);
    assert!(asks(&app).contains(first), "the second waits: {}", asks(&app));
    answer_open(&mut app, false);
    plugin_runs::poll(&mut app);
    assert!(asks(&app).contains(second), "{}", asks(&app));
}

/// While install checks take every worker, another install is refused, and so is a plug-in command, and the status line
/// shows why without naming a run to cancel. The refusal is cleared once a check ends, also when the module it checked
/// then asks for approval.
#[test]
fn on_the_web_a_refusal_for_want_of_a_worker_clears_when_a_check_ends() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.fullworkers";
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":["doc.read"]}}"#);
    let module = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, TRIANGLE)).unwrap());
    for _ in 0..plugin_runs::MAX_WORKERS {
        app.run("ui.installPlugin", json!({"dataBase64": module})).unwrap();
    }
    let busy = plugin_runs::WORKERS_BUSY;
    assert_eq!(app.run("ui.installPlugin", json!({"dataBase64": module})).unwrap_err(), busy);
    assert_eq!(app.run(&format!("plugin.{id}.same"), json!({})).unwrap_err(), busy);
    fake.ready(0);
    plugin_runs::poll(&mut app);
    assert_eq!(app.ui.status, busy, "every worker is still taken");
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.pending_plugin_install.is_some(), "the checked module asks for approval");
    assert_ne!(app.ui.status, busy, "a worker is free");
}

/// The refusal for want of a worker is also cleared when a filter run, not a check, frees the worker.
#[test]
fn on_the_web_a_refusal_for_want_of_a_worker_clears_when_a_run_ends() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.lastworker";
    install_light(&mut app, id, false, "{}", "");
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    let checked = tpl::returning(&tpl::manifest("test.ui.web.lastworker.checked", "filter", "{}"), TRIANGLE);
    let module = vectorcraft_format::base64_encode(&wat::parse_str(checked).unwrap());
    for _ in 1..plugin_runs::MAX_WORKERS {
        app.run("ui.installPlugin", json!({"dataBase64": module})).unwrap();
    }
    let refused = app.run("ui.installPlugin", json!({"dataBase64": module})).unwrap_err();
    assert_eq!(refused, plugin_runs::WORKERS_BUSY);
    app.status(refused.clone());
    fake.ready(0);
    plugin_runs::poll(&mut app);
    assert_eq!(app.ui.status, refused, "the run goes on");
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty(), "the run ended");
    assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1, "it added its triangle");
    assert!(app.ui.status.is_empty(), "a worker is free: {}", app.ui.status);
}

/// Plug-in files picked together in File › Open on the web are checked one at a time: the second
/// file's check starts once the first one has been checked and installed (#11373).
#[test]
fn on_the_web_plugin_files_picked_together_are_checked_in_turn() {
    let (mut app, fake) = web_app();
    let module = |id: &str| wat::parse_str(tpl::returning(&tpl::manifest(id, "filter", "{}"), TRIANGLE)).unwrap();
    let (first, second) = ("test.ui.web.pickedfirst", "test.ui.web.pickedsecond");
    crate::opening::queue(&mut app, [("first.wasm".to_string(), Some(module(first))), ("second.wasm".to_string(), Some(module(second)))]);
    assert_eq!(fake.started.borrow().len(), 1, "the second file waits while the first is checked");
    assert_eq!(app.opening.queued.len(), 1);
    fake.ready(0);
    plugin_runs::poll(&mut app);
    fake.serve(0);
    plugin_runs::poll(&mut app);
    assert!(registry::get(first).is_some());
    crate::opening::poll(&mut app);
    assert_eq!(fake.started.borrow().len(), 2, "the second file's check starts once the first installed");
    fake.ready(1);
    plugin_runs::poll(&mut app);
    fake.serve(1);
    plugin_runs::poll(&mut app);
    assert!(registry::get(second).is_some());
    registry::remove(first);
    registry::remove(second);
}

/// While a dialog is open, a command call waiting in the inbox is not answered, so it doesn't keep
/// the run, and its hold on the documents, past the run's deadline.
#[test]
fn on_the_web_a_call_waiting_under_a_dialog_ends_at_the_time_budget() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.callunderdialog";
    install_caller(&mut app, id, TRIANGLE);
    let doc = app.session.doc().unwrap().doc.clone();
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    assert!(app.session.plugin_calls_open());
    open_dialog(&app);
    fake.ready(0);
    plugin_runs::poll(&mut app);
    assert_eq!(fake.worker(0).sent.borrow().len(), 1, "the run is posted under the dialog");
    // The worker runs it to its command call, which waits for the dialog.
    fake.serve(0);
    plugin_runs::poll(&mut app);
    let call_waits = matches!(fake.worker(0).inbox.borrow().queued().front(), Some(vectorcraft_plugins::worker::FromWorker::Call { .. }));
    assert!(call_waits, "the command call waits in the inbox");
    assert_eq!(app.plugin_runs.running.len(), 1, "within its time budget");
    fake.clock.set(vectorcraft_plugins::Limits::default().wall_time_ms as f64 + plugin_runs::GRACE_MS);
    plugin_runs::poll(&mut app);
    assert!(app.plugin_runs.running.is_empty() && fake.worker(0).terminated.get());
    assert!(!app.session.plugin_calls_open(), "the documents are free again");
    assert_eq!(app.session.doc().unwrap().doc, doc);
}

/// The progress window shows the run that holds the documents at once, with Cancel only, also when
/// a run that started before it is running.
#[test]
fn on_the_web_the_progress_window_shows_the_run_that_holds_the_documents_first() {
    let (mut app, _fake) = web_app();
    let (plain, caller) = ("test.ui.web.showplain", "test.ui.web.showholder");
    install_light(&mut app, plain, false, "{}", "");
    install_caller(&mut app, caller, TRIANGLE);
    app.run("plugin.dialog", json!({"id": plain})).unwrap();
    app.run("plugin.dialog", json!({"id": caller})).unwrap();
    let shown = plugin_runs::shown(&app).expect("the run's window");
    assert_eq!(shown.title, format!("Running “Test {caller}”…"));
    assert_eq!((shown.cancel, shown.hide), ("plugin.cancelRuns", None), "with Cancel only");
    app.run("plugin.cancelRuns", json!({})).unwrap();
}

#[test]
fn browser_file_inboxes_wait_for_a_run_that_holds_the_documents() {
    let (mut app, _fake) = web_app();
    let id = "test.ui.web.held.file.inbox";
    install_caller(&mut app, id, TRIANGLE);
    let bytes = vectorcraft_format::save(&app.session.doc().unwrap().doc, true);
    let incoming = crate::services::Inbox::default();
    let page = crate::services::Inbox::default();
    app.services.inbox = Some(incoming.clone());
    app.services.page_inbox = Some(page.clone());
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    let before = app.session.documents().len();
    let active = app.session.active().unwrap().uid;
    incoming.lock().unwrap().push(("Incoming.vectorcraft".into(), bytes.clone()));
    page.lock().unwrap().push(("Page.vectorcraft".into(), bytes));
    app.drain_inbox();
    assert_eq!(app.session.documents().len(), before);
    assert_eq!(app.session.active().unwrap().uid, active);
    assert_eq!(incoming.lock().unwrap().len(), 1);
    assert_eq!(page.lock().unwrap().len(), 1);
    app.run("plugin.cancelRuns", json!({})).unwrap();
    app.drain_inbox();
    assert_eq!(app.session.documents().len(), before + 2);
    assert!(incoming.lock().unwrap().is_empty());
    assert!(page.lock().unwrap().is_empty());
}

/// While a script runs, a worker run still gets its request and its time budget still ends it, and
/// no other run starts in a worker.
#[test]
fn on_the_web_a_worker_run_is_ended_at_its_time_budget_while_a_script_runs() {
    let (mut app, fake) = web_app();
    let id = "test.ui.web.underscript";
    install_light(&mut app, id, false, "{}", "");
    app.session.prefs.show_external_script_warning = false;
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    fake.ready(0);
    crate::menus::run_ui_command(&mut app, "ui.runScript", &json!({"source": "while (true) {}"})).unwrap().unwrap();
    assert!(app.session.script_running());
    app.poll_finished_work();
    assert_eq!(fake.worker(0).sent.borrow().len(), 1, "the run is posted while the script runs");
    assert!(app.run("plugin.dialog", json!({"id": id})).is_err(), "no new worker run");
    fake.clock.set(vectorcraft_plugins::Limits::default().wall_time_ms as f64 + plugin_runs::GRACE_MS);
    app.poll_finished_work();
    assert!(app.plugin_runs.running.is_empty() && fake.worker(0).terminated.get());
    app.run("script.stop", json!({})).unwrap();
    while app.session.script_running() {
        crate::script_runs::poll(&mut app);
    }
}
