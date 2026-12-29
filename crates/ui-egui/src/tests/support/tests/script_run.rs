/// An app with a document, whose folder listings take no time.
fn app() -> VectorcraftApp {
    let mut session = Session::new();
    session.set_script_listing_clock(Clock::Fixed(std::time::Duration::ZERO));
    let mut app = crate::testing::windowed(VectorcraftApp::new(session, crate::Services::default()));
    app.run("file.new", json!({})).unwrap();
    app
}

fn objects(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum()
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
