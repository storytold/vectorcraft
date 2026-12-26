/// What the app wrote: (path, bytes).
type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

const DESKTOP_REFUSAL: &str = "Printing Untitled-1 failed: the driver ended the job without spooling it";

fn late_refusal_app() -> (VectorcraftApp, mpsc::Sender<()>) {
    struct LateRefusal {
        release: Arc<Mutex<mpsc::Receiver<()>>>,
        test_thread: std::thread::ThreadId,
    }
    impl PrintService for LateRefusal {
        fn printers(&mut self) -> Vec<Printer> {
            vec![Printer::new("Engraver")]
        }
        fn print(&mut self, _: &PrintJob) -> Result<String, String> {
            Err("UI thread must not submit".into())
        }
        fn scripts_may_print(&self) -> bool {
            true
        }
        fn shared_print(&self) -> Option<crate::print::SharedPrintFn> {
            let release = self.release.clone();
            let test_thread = self.test_thread;
            Some(Arc::new(move |job| {
                assert_ne!(std::thread::current().id(), test_thread, "print submission ran on the test thread");
                if job.title == "Script batch" {
                    return Err("the script printer is offline".into());
                }
                release.lock().unwrap().recv().unwrap();
                Err("the driver ended the job without spooling it".into())
            }))
        }
    }
    let (release, wait) = mpsc::channel();
    let services = Services {
        print: Some(Box::new(LateRefusal { release: Arc::new(Mutex::new(wait)), test_thread: std::thread::current().id() })),
        write_shared: Some(Arc::new(|_, _| Err("printing must not write a document".into()))),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("file.new", json!({ "width": 100, "height": 80 })).unwrap();
    (app, release)
}
