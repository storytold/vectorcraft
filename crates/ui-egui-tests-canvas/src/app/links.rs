use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::VectorcraftApp;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// An app whose host opens `file:` URLs by recording them in the returned list.
    fn app_opening_files() -> (VectorcraftApp, Rc<RefCell<Vec<String>>>) {
        let opened = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&opened);
        let services = crate::Services {
            open_file_url: Some(Box::new(move |url: &str| {
                seen.borrow_mut().push(url.to_owned());
                Ok(())
            })),
            ..Default::default()
        };
        (VectorcraftApp::new(vectorcraft_engine::Session::new(), services), opened)
    }

    /// The URLs the next frame of `app` asked egui to open.
    fn opened_in_frame(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<String> {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.tick(ui.ctx()));
        out.textures_delta.clear();
        out.platform_output
            .commands
            .into_iter()
            .filter_map(|c| match c {
                egui::OutputCommand::OpenUrl(open) => Some(open.url),
                _ => None,
            })
            .collect()
    }

    /// A file the app wrote opens through the host once, outside egui's links, which the UI
    /// runtime's link opener would drop; a web link still goes to egui.
    #[test]
    fn a_written_file_opens_through_the_host_and_a_web_link_through_egui() {
        let (mut app, files) = app_opening_files();
        let ctx = crate::testing::ui_context();

        app.open_url("FILE:///tmp/out.pdf");
        assert!(opened_in_frame(&mut app, &ctx).is_empty(), "the file URL is not handed to egui");
        assert_eq!(*files.borrow(), ["FILE:///tmp/out.pdf"], "the host opens the file URL");
        assert!(opened_in_frame(&mut app, &ctx).is_empty());
        assert_eq!(files.borrow().len(), 1, "a frame without a request opens nothing again");

        app.open_link("help.discord");
        assert_eq!(opened_in_frame(&mut app, &ctx), ["https://discord.gg/artcraft"]);
        assert_eq!(files.borrow().len(), 1, "a web link does not reach the file opener");
    }

    /// Without the host's file opener (the web build), a `file:` URL goes to egui as before.
    #[test]
    fn without_a_file_opener_a_file_url_goes_to_egui() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        app.open_url("file:///tmp/out.svg");
        assert_eq!(opened_in_frame(&mut app, &ctx), ["file:///tmp/out.svg"]);
    }

    /// The status bar shows why a written file did not open in the browser, and the errors that the system reports after
    /// it took a file or a link. Errors that come before the same frame are shown together.
    #[test]
    fn the_status_bar_shows_what_the_system_could_not_open() {
        let (end, ended) = std::sync::mpsc::channel();
        let services = crate::Services {
            open_file_url: Some(Box::new(|url: &str| Err(format!("can't open {url}: no browser")))),
            launches: Some(vectorcraft_ui_egui::Launches { count: Default::default(), ended }),
            ..Default::default()
        };
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
        let ctx = crate::testing::ui_context();
        app.open_url("file:///tmp/out.svg");
        app.status("Saved /tmp/out.svg");
        let warnings = ["Some artwork was rasterized", "Some fonts were left out"].map(str::to_owned);
        app.ui.status_notes = Some((app.ui.status.clone(), warnings.to_vec()));
        opened_in_frame(&mut app, &ctx);
        let browser_error = "can't open file:///tmp/out.svg: no browser";
        assert_eq!(app.ui.status, browser_error);
        let notes = [browser_error.to_owned()].into_iter().chain(warnings).collect::<Vec<_>>();
        assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes.clone())));
        let errors = ["/tmp/Poster.psd", "https://discord.gg/artcraft"].map(|path| format!("can't open {path}: the system could not open it"));
        for (launch, error) in (1..).zip([Some(&errors[0]), None, Some(&errors[1])]) {
            end.send(vectorcraft_ui_egui::LaunchEnd { launch, error: error.cloned() }).unwrap();
        }
        opened_in_frame(&mut app, &ctx);
        let status = format!("{} (+1)", errors[0]);
        assert_eq!(app.ui.status, status);
        assert_eq!(app.ui.status_notes, Some((status, errors.into_iter().chain(notes).collect())));
    }
}
