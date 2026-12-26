/// An app in a window of its own.
fn app() -> VectorcraftApp {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}
