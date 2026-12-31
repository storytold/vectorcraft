/// An EPS whose program the reader doesn't know, with an EPSI preview of 4 by 2 pixels.
const PREVIEW_EPS: &[u8] = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n\
    %%BeginPreview: 4 2 1 2\n% C0\n% C0\n%%EndPreview\nfrobnicate\n";

/// The user's Paste, waited for when it reads on the paste worker.
fn user_pastes(app: &mut VectorcraftApp) {
    crate::tests_background::threaded(app);
    app.set_place_off_the_ui_thread(true);
    crate::menus::invoke(app, "edit.paste", json!({}));
    while !app.places_pending().is_empty() {
        let waiting = app.places_pending().len();
        crate::placing::wait(app);
        crate::placing::poll(app);
        assert!(app.places_pending().len() < waiting, "the paste that was read is done");
    }
}
