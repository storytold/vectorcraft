//! Background jobs on a thread that a test holds and lets go, and the files they write.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use vectorcraft_engine::Session;

use crate::{Services, VectorcraftApp, background};

/// The files an app wrote, each with its path, in order.
pub type Files = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// Holds the background writer until opened.
#[derive(Clone, Default)]
pub struct Gate(Arc<AtomicBool>);

impl Gate {
    pub fn open(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn wait(&self) {
        while !self.0.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Open the gate once this thread starts to wait for a background job ([`background::wait_until`]).
    /// The flag returned says whether it did.
    pub fn open_on_wait(&self) -> std::rc::Rc<std::cell::Cell<bool>> {
        let (gate, opened) = (self.clone(), std::rc::Rc::new(std::cell::Cell::new(false)));
        let flag = opened.clone();
        background::ON_WAIT.set(Some(Box::new(move || {
            flag.set(true);
            gate.open();
        })));
        opened
    }
}

/// Gives `app` a window host over `jobs`, as the window installs it, so its background work runs
/// where the test says.
pub fn with_jobs(app: &mut VectorcraftApp, jobs: Arc<dyn craft::host::Jobs>) {
    let ctx = crate::testing::ui_context();
    install_jobs(&ctx, jobs);
    *app.ui_ctx_mut() = Some(ctx);
}

/// Installs a window host over `jobs` in `ctx`.
fn install_jobs(ctx: &egui::Context, jobs: Arc<dyn craft::host::Jobs>) {
    craft::host::Host::builder(craft::host::AppInfo { id: "vectorcraft", name: "VectorCraft", version: env!("CARGO_PKG_VERSION") })
        .jobs(jobs)
        .install(ctx);
}

/// [`threaded`] in the window `app` already has, so its open dialogs stay.
pub fn threaded_in_window(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx_mut().clone().expect("the app has a window");
    install_jobs(&ctx, Arc::new(craft::host::ThreadJobs));
}

/// Background work on a thread per job, so a writer that waits on a [`Gate`] doesn't hold the test.
pub fn threaded(app: &mut VectorcraftApp) {
    with_jobs(app, Arc::new(craft::host::ThreadJobs));
}

/// An app whose thread-safe writer records files once `gate` opens.
pub fn app(gate: Gate) -> (VectorcraftApp, Files) {
    let files = Files::default();
    let f = files.clone();
    let services = Services {
        write: Some(Box::new(|_: &str, _: &[u8]| Err("the UI thread must not write here".into()))),
        write_shared: Some(Arc::new(move |p: &str, b: &[u8]| {
            gate.wait();
            f.lock().unwrap().push((p.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    threaded(&mut app);
    (app, files)
}

/// The paths of `files`, in the order they were written.
pub fn written(files: &Files) -> Vec<String> {
    files.lock().unwrap().iter().map(|(p, _)| p.clone()).collect()
}

/// The status bar's texts in one headless frame.
pub fn status_bar_texts(app: &mut VectorcraftApp) -> Vec<String> {
    let ctx = crate::testing::ui_context();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| crate::chrome::status_bar(app, ui));
    out.textures_delta.clear();
    super::labels::text_shapes(&out).into_iter().map(|(t, _)| t.galley.text().to_string()).collect()
}

/// An app whose thread-safe writer fails with `e` once `gate` opens.
pub fn failing(gate: Gate, e: &'static str) -> VectorcraftApp {
    let services = Services {
        write: Some(Box::new(|_: &str, _: &[u8]| Err("the UI thread must not write here".into()))),
        write_shared: Some(Arc::new(move |_: &str, _: &[u8]| {
            gate.wait();
            Err(e.into())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    threaded(&mut app);
    app
}
