const A: &str = "/docs/a.vectorcraft";
const B: &str = "/docs/b.vectorcraft";

/// Adds a modified document and starts its save to `path`, which the gate holds → its uid.
fn start_save(app: &mut VectorcraftApp, path: &str) -> u64 {
    app.now_override = Some(0.0);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(app);
    assert_eq!(app.run("file.save", json!({"path": path})).unwrap()["background"], true);
    app.session.active().unwrap().uid
}

fn rect(app: &mut VectorcraftApp) {
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
}

fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
}

/// Runs `f`, which must not wait for the file the gate holds.
fn at_once<R>(app: &mut VectorcraftApp, gate: &Gate, f: impl FnOnce(&mut VectorcraftApp) -> R) -> R {
    let waited = gate.open_on_wait();
    let r = f(app);
    background::ON_WAIT.set(None);
    assert!(!waited.get(), "the interface waited for the file");
    r
}

/// Lets the files be written and applies the results, then draws the frames in which what waited goes on.
fn release(app: &mut VectorcraftApp, gate: &Gate) {
    gate.open();
    background::wait_until(app, |_| false);
    frame(app);
    frame(app);
}

fn asks_to_save(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|h| h.is_open::<HostedUnsavedChangesDialog>())
}

/// Answers the question about unsaved changes and draws the frame that reads the answer.
fn answer(app: &mut VectorcraftApp, answer: CloseAnswer) {
    let ctx = app.ui_ctx().clone().unwrap();
    app.dialogs().unwrap().with(|h| {
        h.get_mut::<HostedUnsavedChangesDialog>().expect("the question is open").set_answer(answer);
        h.confirm::<HostedUnsavedChangesDialog>(&ctx);
    });
    frame(app);
}

fn close_dialogs(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    app.dialogs().unwrap().with(|h| {
        for d in h.open_dialogs() {
            h.cancel_by_id(&ctx, d.id);
        }
    });
    frame(app);
}

/// Keeps recovery copies in memory.
fn recovery(app: &mut VectorcraftApp) -> Arc<MemoryStore> {
    let store = Arc::new(MemoryStore::default());
    app.session.recovery.set_store(store.clone());
    store
}

fn copies(store: &MemoryStore) -> usize {
    store.list().unwrap().iter().filter(|n| n.ends_with(".vectorcraft")).count()
}

/// A modified document whose file [`A`] was written, and a gate that holds the files written next → the app, the
/// gate, the files and the document's uid.
fn modified() -> (VectorcraftApp, Gate, Files, u64) {
    let gate = Gate::default();
    let (mut app, files) = app(gate.clone());
    let uid = start_save(&mut app, A);
    release(&mut app, &gate);
    let held = Gate::default();
    let (g, recorded) = (held.clone(), files.clone());
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        g.wait();
        recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    rect(&mut app);
    (app, held, files, uid)
}

/// The number of objects in each file, in the order they were written.
fn nodes(files: &Files) -> Vec<usize> {
    files.lock().unwrap().iter().map(|(_, bytes)| vectorcraft_format::load(bytes).unwrap().node_count()).collect()
}

/// A [`modified`] document, `command` asked for and answered with Save → the app, the gate that holds the file and the
/// document's uid.
fn answered_save(command: &str) -> (VectorcraftApp, Gate, u64) {
    let (mut app, held, _, saving) = modified();
    app.run(command, json!({})).unwrap();
    answer(&mut app, CloseAnswer::Save);
    assert!(app.background.busy_with(saving), "the file is being written: {}", app.ui.status);
    (app, held, saving)
}

fn uids(app: &VectorcraftApp) -> Vec<u64> {
    app.session.documents().iter().map(|d| d.uid).collect()
}

/// The documents File › Reopen Closed Document lists.
fn listed(app: &VectorcraftApp) -> Vec<u64> {
    app.session.closed_documents().iter().map(|c| c.uid()).collect()
}
