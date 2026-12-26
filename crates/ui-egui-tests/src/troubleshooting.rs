use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::troubleshooting::*;

mod tests {
    use vectorcraft_engine::Session;

    use super::*;

    #[test]
    fn the_launch_notices_name_the_command_that_copies_the_details() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        earlier_session_error(&mut app);
        assert_eq!(app.ui.status, EARLIER_SESSION_ERROR);
        assert!(EARLIER_SESSION_ERROR.contains("Help › Copy Troubleshooting Info"));
        last_session_stopped(&mut app);
        assert_eq!(app.ui.status, LAST_SESSION_STOPPED);
    }
}
