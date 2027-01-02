/// An app with a window context for the dialog host and no document.
pub(in crate::dialogs) fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}
