/// What the app wrote: (path, bytes).
type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// A PPD at `level` with Letter and A4, written as `name` inside the test's fixture directory.
fn ppd_file(dir: &vectorcraft_testkit::TempDir, name: &str, level: u32) -> String {
    let text = format!(
        "*PPD-Adobe: \"4.3\"\n*NickName: \"Proof Setter\"\n*LanguageLevel: \"{level}\"\n*DefaultResolution: 1200dpi\n*DefaultPageSize: Letter\n\
         *PageSize Letter/US Letter: \"<</PageSize[612 792]>>setpagedevice\"\n*PageSize A4/A4: \"<</PageSize[595 842]>>setpagedevice\"\n\
         *ImageableArea Letter/US Letter: \"18 36 570 720\"\n*PaperDimension Letter/US Letter: \"612 792\"\n*PaperDimension A4/A4: \"595 842\"\n"
    );
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.to_string_lossy().into_owned()
}

/// A windowed app without a print service that saves what it prints into `written`, with a 100 × 80 document and
/// the Print dialog open; its scripted file picker.
fn app() -> (VectorcraftApp, Written, crate::tests_picks::Picker) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    let picker = crate::tests_picks::scripted(&mut app);
    let written: Written = Rc::default();
    let w = written.clone();
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        w.borrow_mut().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    (app, written, picker)
}

/// Print, then the save dialog's answer `path`.
fn print_to(app: &mut VectorcraftApp, picker: &crate::tests_picks::Picker, path: &str) {
    confirm(app);
    picker.answer_saved(path, None);
    let ctx = app.ui_ctx().clone().expect("the test app has a context");
    crate::tests_picks::poll(app, &ctx);
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
