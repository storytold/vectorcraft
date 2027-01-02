thread_local! {
    /// The panel [`draw`] shows.
    static SHOWN: RefCell<&'static str> = const { RefCell::new("") };
    /// The height of the body [`draw_unscrolled`] drew last.
    static UNSCROLLED_HEIGHT: Cell<f32> = const { Cell::new(0.0) };
}

fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
    super::panel_body(app, ui, SHOWN.with(|s| *s.borrow()));
}

/// Panel `id` over a document with a rectangle selected, after its first frames. While it lasts, no other thread's font
/// or plug-in runs its body ([`Panel::steady`]).
fn panel(id: &'static str) -> Panel {
    panel_with_paint(id, false)
}

fn panel_with_paint(id: &'static str, record: bool) -> Panel {
    SHOWN.with(|s| *s.borrow_mut() = id);
    let app = properties_app();
    let panel = if record { Panel::recording(app, draw) } else { Panel::new(app, draw) };
    let mut panel = panel.steady();
    panel.frame();
    panel.frame();
    panel
}

/// How many times `frames` frames run the body.
fn runs_in(panel: &mut Panel, frames: usize) -> u64 {
    let before = runs();
    for _ in 0..frames {
        panel.frame();
    }
    runs() - before
}

/// Finish requested picture batches and animations before measuring an idle interval. The finite
/// frame count catches runaway work; it is not a wall-clock or rendering-speed bound.
fn finish_requested_frames(panel: &mut Panel, id: &str) {
    let mut quiet = 0;
    for frame in 0..256 {
        panel.frame();
        quiet = if panel.next_frame_asked() { 0 } else { quiet + 1 };
        if quiet == 2 {
            eprintln!("perf19562 settled_panel={id} requested_frames={}", frame + 1);
            return;
        }
    }
    panic!("{id} still requests frames after the fixture's 256-frame runaway guard");
}

/// Rejected app commands advance the dispatch counter but change neither the document nor the panel's contents.
fn unchanged_after_rejected_commands(id: &'static str) {
    let mut panel = panel(id);
    runs_in(&mut panel, 12);
    if id == "glyphs" {
        finish_requested_frames(&mut panel, id);
        assert_eq!(runs_in(&mut panel, 1), 0, "the completed Glyphs frame replays before the measured commands");
        assert!(!panel.next_frame_asked(), "the Glyphs grid has no remaining requested pictures");
    }
    let shown = panel.values();
    let texts = panel.texts();
    let document = panel.app().session.active().map(|d| (d.uid, d.revision));
    let mut body_runs = 0;
    for _ in 0..8 {
        assert!(panel.app().run("__perf19562_unregistered__", json!({})).is_err());
        assert_eq!(panel.app().session.active().map(|d| (d.uid, d.revision)), document);
        body_runs += runs_in(&mut panel, 1);
        assert_eq!(panel.values(), shown, "the rejected command changes no {id} values");
        assert_eq!(panel.texts(), texts, "the rejected command changes no {id} text or placement");
    }
    eprintln!("perf19562 panel={id} rejected_commands=8 body_runs={body_runs}");
    assert_eq!(body_runs, 0, "unchanged {id} inputs must replay after rejected commands");
}

/// Sends a pointer event of `kind` at (`x`, `y`) in document space to the active tool.
fn pointer(panel: &mut Panel, kind: vectorcraft_tools::PointerKind, x: f64, y: f64) {
    let mut app = panel.app();
    let view = app.view_info();
    app.session.pointer(&vectorcraft_tools::PointerEvent::new(kind, x, y), view).unwrap();
}

/// Starts a drag of `tool` at (`x`, `y`) and moves it until the drag previews its edit, then runs one frame.
fn start_drag(panel: &mut Panel, tool: &str, x: f64, y: f64) {
    use vectorcraft_tools::PointerKind;
    panel.app().select_tool(tool);
    runs_in(panel, 10);
    pointer(panel, PointerKind::Down, x, y);
    for d in [4.0, 8.0, 12.0] {
        pointer(panel, PointerKind::Drag, x + d, y + d);
    }
    assert!(panel.app().session.interaction_joined_by_tool(), "the {tool} drag previews its edit");
    runs_in(panel, 1);
}

/// How many times ten more moves of a drag from (`x`, `y`) run the body, one frame after each.
fn runs_in_moves(panel: &mut Panel, x: f64, y: f64) -> u64 {
    let mut runs = 0;
    for k in 0..10 {
        let d = 14.0 + 2.0 * k as f64;
        pointer(panel, vectorcraft_tools::PointerKind::Drag, x + d, y + d * 0.5);
        runs += runs_in(panel, 1);
    }
    runs
}

/// The number a field's value text starts with, before its unit: 42.5 for "42.5 pt".
fn leading_number(value: &str) -> Option<f64> {
    let end = value.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(value.len());
    value[..end].parse().ok()
}

/// Creates a document with a rectangle selected, after the installed fonts' scan ends. The jobs queued through its
/// host run on the calling thread.
fn properties_app() -> VectorcraftApp {
    // A body that waits for a job's picture (a Layers row thumbnail made on a lane) runs in every pass until the
    // picture lands, and asks for no pass while it waits. On a worker thread, how many passes that takes depends
    // on the machine's load, so a pass meant to replay could run the body. Inline jobs finish in the pass that
    // queues them, and their wake asks for the pass that applies the picture.
    properties_app_with_jobs(std::sync::Arc::new(craft::host::InlineJobs))
}

/// [`properties_app`] with its background jobs run by `jobs`.
fn properties_app_with_jobs(jobs: std::sync::Arc<dyn craft::host::Jobs>) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    // The scan of the installed fonts, which the app starts, changes the fonts' generation when it ends, and the
    // bodies' inputs hold that generation: wait for it, or an idle frame that it ends in runs the body.
    vectorcraft_text::FontDb::global().family_list();
    app.host = std::sync::Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs).build());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app
}

/// Adds type to `app`'s document and selects it, with the Type tool editing it and the caret at its end.
fn edit_type(app: &mut VectorcraftApp) {
    let text = app.run("text.create", json!({"x": 100, "y": 140, "text": "HHHH", "size": 36})).unwrap();
    let text = text["id"].as_u64().expect("text.create answers the new type's id");
    app.run("select.set", json!({"ids": [text]})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": text, "anchor": 4, "caret": 4}));
}

/// Panel `id` over a document with type in it selected, the Type tool editing the type with the caret at its end,
/// after its first frames.
fn typing_panel(id: &'static str) -> Panel {
    let mut panel = panel(id);
    edit_type(&mut panel.app());
    runs_in(&mut panel, 12);
    if id == "glyphs" {
        finish_requested_frames(&mut panel, id);
    }
    panel
}

/// Types `text` with the Type tool, as a key typed on the canvas does.
fn type_into_canvas(panel: &mut Panel, text: &str) {
    let mut app = panel.app();
    let view = app.view_info();
    app.session.tool_text(text, view).unwrap();
}
