/// This thread's context, with a host whose jobs run on threads. Tests run on threads of their
/// own, each with its own listing.
fn ctx() -> egui::Context {
    thread_local!(static CTX: egui::Context = {
        let ctx = crate::testing::ui_context();
        Host::builder(AppInfo { id: "vectorcraft", name: "VectorCraft", version: "0" }).jobs(Arc::new(ThreadJobs)).install(&ctx);
        ctx
    });
    CTX.with(Clone::clone)
}

/// A fresh folder for test `name`, holding an empty `Scripts` folder, removed when the test ends.
fn folder(name: &str) -> vectorcraft_testkit::TempDir {
    let dir = vectorcraft_testkit::TempDir::new(&format!("scripts-menu-{name}"));
    std::fs::create_dir_all(dir.join("Scripts")).unwrap();
    dir
}

/// An app with a document whose Scripts folder is `dir`'s, and whose folder listings take no time.
fn app(dir: &std::path::Path) -> VectorcraftApp {
    let mut session = Session::new();
    session.set_script_listing_clock(vectorcraft_engine::script::folder::Clock::Fixed(Duration::ZERO));
    session.attach_scripts_dir(dir.join("Scripts"));
    let mut app = VectorcraftApp::new(session, crate::Services::default());
    *app.ui_ctx_mut() = Some(ctx());
    app.run("file.new", json!({})).unwrap();
    app
}

/// Writes the script `name` (`/` between its folders) in `dir`'s Scripts folder; returns its path
/// as a listing gives it.
fn write(dir: &std::path::Path, name: &str, text: &str) -> String {
    let path = name.split('/').fold(dir.join("Scripts"), |path, part| path.join(part));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path.to_string_lossy().into_owned()
}

/// Menu items as text: a command's label, `label/[…]` for a submenu, `(text)` for a note and `-`
/// for a separator.
fn shape(nodes: &[Node]) -> String {
    let one = |node: &Node| match node {
        Node::Item(item) if item.command.id == menus::PLACEHOLDER => format!("({})", item.label),
        Node::Item(item) => item.label.clone(),
        Node::Submenu { label, children, .. } => format!("{label}/[{}]", shape(children)),
        Node::Heading(text) => format!("({text})"),
        Node::Separator => "-".to_string(),
        _ => "?".to_string(),
    };
    nodes.iter().map(one).collect::<Vec<_>>().join(", ")
}

fn finish(app: &mut VectorcraftApp) {
    for _ in 0..10_000 {
        if !app.session.script_running() {
            return;
        }
        script_runs::poll(app);
    }
    panic!("the script did not end");
}

const DRAW: &str = "vc.run('shape.rectangle', {x:0,y:0,width:10,height:10}); vc.run('shape.rectangle', {x:20,y:0,width:10,height:10});";

/// The items File › Scripts always ends with.
const FIXED: &str = "Check Script…, Other Script…";

/// The names of the runs the Script Console started, in order.
fn started(app: &VectorcraftApp) -> Vec<String> {
    let lines = app.session.script_console().to_json();
    lines["lines"].as_array().unwrap().iter().filter(|l| l["kind"] == "start").map(|l| l["name"].as_str().unwrap().to_string()).collect()
}

/// `dir`'s `Startup Scripts` folder, attached to `app`, holding `a.jsx` that draws one rectangle.
fn startup_folder(app: &mut VectorcraftApp, dir: &std::path::Path) {
    let startup = dir.join("Startup Scripts");
    std::fs::create_dir_all(&startup).unwrap();
    std::fs::write(startup.join("a.jsx"), "vc.run('shape.rectangle', {x:40,y:0,width:10,height:10});").unwrap();
    app.session.attach_startup_scripts_dir(startup);
}
