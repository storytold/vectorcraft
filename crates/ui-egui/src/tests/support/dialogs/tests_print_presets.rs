fn new_app(services: Services) -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), services))
}
