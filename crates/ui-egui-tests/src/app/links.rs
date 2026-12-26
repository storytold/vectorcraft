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
}
