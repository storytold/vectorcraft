type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// An app whose writer records what it is given.
fn app() -> (VectorcraftApp, Written) {
    let written = Written::default();
    let w = written.clone();
    let services = Services {
        write: Some(Box::new(move |p: &str, b: &[u8]| {
            w.borrow_mut().push((p.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    (windowed(services), written)
}

/// An app with `services` and a window context, where its dialogs open.
fn windowed(services: Services) -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), services))
}

/// A host that keeps each job for the test to run.
#[derive(Default)]
struct Held(std::sync::Mutex<Vec<Box<dyn FnOnce() + Send>>>);

impl craft::host::Jobs for Held {
    fn spawn(&self, _name: &str, job: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().push(job);
    }
}

impl Held {
    /// Runs the jobs held so far → how many there were.
    fn run_all(&self) -> usize {
        let jobs = std::mem::take(&mut *self.0.lock().unwrap());
        let n = jobs.len();
        jobs.into_iter().for_each(|job| job());
        n
    }
}

/// A folder with `a.svg` and `b.svg`, an Open Recent list of `sub/../a.svg` and `b.svg` saved with
/// no resolved paths, and an app whose background jobs wait for the test → (app, jobs, folder,
/// `a.svg`, `sub/../a.svg`, `b.svg`).
fn legacy_recent() -> (VectorcraftApp, std::sync::Arc<Held>, tempfile::TempDir, String, String, String) {
    let (mut app, _) = app();
    let held = std::sync::Arc::new(Held::default());
    crate::tests::background::with_jobs(&mut app, held.clone());
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let file = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
    let (a, up, b) = (file("a.svg"), file("sub/../a.svg"), file("b.svg"));
    std::fs::write(&a, "<svg/>").unwrap();
    std::fs::write(&b, "<svg/>").unwrap();
    app.ui.recent_files = vec![up.clone(), b.clone()];
    (app, held, dir, a, up, b)
}
