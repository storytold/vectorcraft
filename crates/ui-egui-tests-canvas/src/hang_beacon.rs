use std::{path::PathBuf, sync::Mutex};

use craft::platform::clipboard::{ClipboardBackend, ClipboardError, ClipboardImage, Flavor, ProcessWide, TryLaterRead};

pub(crate) use vectorcraft_ui_egui::hang_beacon::*;

mod tests {
    use super::*;

    #[test]
    fn every_mark_moves_the_step_and_the_stage_reads_back() {
        let b = Beacon::new();
        let first = b.sample();
        assert_eq!((first.stage, first.activity), (Stage::Idle, Activity::None));
        b.enter(Stage::Interface);
        let s = b.sample();
        assert!(s.step > first.step);
        assert_eq!(s.stage, Stage::Interface);
        b.command("edit.copy");
        assert!(b.sample().step > s.step);
        b.enter(Stage::Idle);
        assert!(!b.sample().stage.busy());
    }

    #[test]
    fn an_activity_ends_with_its_guard_and_restores_the_one_before() {
        let b = Beacon::new();
        {
            let _write = b.activity(Activity::ClipboardWrite);
            {
                let _read = b.activity(Activity::ClipboardRead);
                assert_eq!(b.sample().activity, Activity::ClipboardRead);
            }
            assert_eq!(b.sample().activity, Activity::ClipboardWrite);
        }
        assert_eq!(b.sample().activity, Activity::None);
    }

    #[test]
    fn only_the_last_commands_and_frames_are_kept_oldest_first() {
        let b = Beacon::new();
        for n in 0..RECENT_COMMANDS + 3 {
            b.command(&format!("cmd.{n}"));
        }
        let commands = b.recent_commands().unwrap_or_default();
        assert_eq!(commands.len(), RECENT_COMMANDS);
        assert_eq!(commands.first().map(String::as_str), Some("cmd.3"));
        assert_eq!(commands.last().map(String::as_str), Some("cmd.10"));
        for n in 0..RECENT_FRAMES + 2 {
            b.frame(FrameTime { work_ms: n as f32, previous_total_ms: None }, 2);
            b.drew(n as f32);
        }
        let drawings = b.recent_drawings().unwrap_or_default();
        assert_eq!((drawings.len(), drawings.first()), (RECENT_FRAMES, Some(&2.0)));
        let frames = b.recent_frames().unwrap_or_default();
        assert_eq!(frames.len(), RECENT_FRAMES);
        assert_eq!(frames.first().map(|f| f.work_ms), Some(2.0));
        assert_eq!(b.documents(), 2);
    }

    /// Only a main window frame that asks for the next one at once starts a timer.
    #[test]
    fn the_drawing_after_a_frame_is_timed_only_when_it_asked_for_the_next_frame() {
        let (main, panel) = (Some(egui::ViewportId::ROOT), Some(egui::ViewportId::from_hash_of("panel")));
        let start = std::time::Instant::now();
        let later = start + std::time::Duration::from_millis(250);
        let mut drawing = Drawing::default();
        assert_eq!(drawing.started(later), None, "no frame before");
        drawing.ended(Stage::Drawing, main, start);
        drawing.ended(Stage::Idle, main, start);
        assert_eq!(drawing.started(later), None, "the window waited for input");
        drawing.ended(Stage::Drawing, main, start);
        drawing.ended(Stage::Drawing, panel, start);
        assert_eq!(drawing.started(later), None, "a floating window was drawn within the frame");
        drawing.ended(Stage::Drawing, main, start);
        drawing.ended(Stage::Drawing, None, start);
        assert_eq!(drawing.started(later), None, "no window was shown");
        drawing.ended(Stage::Drawing, main, start);
        assert_eq!(drawing.started(later), Some(250.0));
        assert_eq!(drawing.started(later), None, "each frame is timed once");
        drawing.ended(Stage::Drawing, main, later);
        assert_eq!(drawing.started(start), None, "the frame ended after the next one started");
    }

    #[test]
    fn a_command_run_every_frame_does_not_push_out_the_ones_before() {
        let b = Beacon::new();
        for n in 0..RECENT_COMMANDS - 2 {
            b.command(&format!("cmd.{n}"));
        }
        // Two panels that each run a query every frame.
        for _ in 0..100 {
            b.command("symbol.list");
            b.command("swatch.list");
        }
        b.command("cmd.0");
        let commands = b.recent_commands().unwrap_or_default();
        let want: Vec<String> = ["cmd.1", "cmd.2", "cmd.3", "cmd.4", "cmd.5", "symbol.list", "swatch.list", "cmd.0"].map(String::from).to_vec();
        assert_eq!(commands, want);
    }

    #[test]
    fn a_frame_with_input_ends_drawing_unless_the_window_is_hidden_or_handed_to_the_system() {
        use egui::ViewportCommand as C;
        assert_eq!(after_frame(true, true, &[]), Stage::Drawing);
        assert_eq!(after_frame(true, true, &[C::Focus]), Stage::Drawing);
        assert_eq!(after_frame(false, true, &[]), Stage::Idle);
        assert_eq!(after_frame(true, false, &[]), Stage::Idle);
        for c in [C::Minimized(true), C::Visible(false), C::StartDrag, C::BeginResize(egui::ResizeDirection::East)] {
            assert_eq!(after_frame(true, true, std::slice::from_ref(&c)), Stage::Idle, "{c:?}");
        }
    }

    #[test]
    fn input_is_events_or_files() {
        let mut raw = egui::RawInput::default();
        assert!(!had_input(&raw));
        raw.hovered_files.push(egui::HoveredFile::default());
        assert!(had_input(&raw));
        #[derive(Debug)]
        struct Dropped;
        impl egui::DroppedFile for Dropped {
            fn path(&self) -> &std::path::Path {
                std::path::Path::new("a.svg")
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                Ok(Vec::new())
            }
        }
        let mut raw = egui::RawInput::default();
        raw.dropped_files.push(std::sync::Arc::new(Dropped));
        assert!(had_input(&raw));
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::PointerGone);
        assert!(had_input(&raw));
    }

    #[test]
    fn input_in_a_window_shown_in_line_is_marked() {
        static B: Beacon = Beacon::new();
        // The host runs a window shown in line as its own pass, with that window's input.
        let child_events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let events = child_events.clone();
        egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
            let id = viewport.ids.this;
            let viewports = std::iter::once((id, egui::ViewportInfo::default())).collect();
            let input = egui::RawInput { viewport_id: id, viewports, events: events.take(), ..Default::default() };
            ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui)).textures_delta.clear();
        });
        let ctx = crate::testing::ui_context();
        ctx.set_embed_viewports(false);
        watch_input(&B, &ctx);
        let child = egui::ViewportId::from_hash_of("floating panel");
        let frame = |main: Vec<egui::Event>| {
            ctx.run_ui(egui::RawInput { events: main, ..Default::default() }, |ui| {
                ui.ctx().show_viewport_immediate(child, egui::ViewportBuilder::default(), |_, _| {});
            })
            .textures_delta
            .clear();
        };
        frame(Vec::new());
        assert!(!B.take_input(), "no input anywhere");
        child_events.replace(vec![egui::Event::PointerGone]);
        frame(Vec::new());
        assert!(B.take_input(), "the floating window's input");
        assert!(!B.take_input(), "taken");
        frame(vec![egui::Event::PointerGone]);
        assert!(B.take_input(), "the main window's input");
    }

    #[test]
    fn a_frame_run_while_a_dialog_waits_is_timed() {
        let b = Beacon::new();
        let _dialog = b.activity(Activity::Dialog);
        assert!(!b.sample().busy(), "the dialog waits for the user");
        {
            let _timed = b.enter_timed(Stage::Interface);
            assert!(b.sample().busy(), "a frame inside the dialog's wait");
            b.enter(Stage::Drawing);
        }
        assert_eq!(b.sample().activity, Activity::Dialog, "the dialog again");
        assert!(!b.sample().busy());
    }

    #[test]
    fn a_window_shown_in_line_handed_to_the_system_is_marked() {
        static B: Beacon = Beacon::new();
        egui::Context::set_immediate_viewport_renderer(|ctx, mut viewport| {
            let id = viewport.ids.this;
            let viewports = std::iter::once((id, egui::ViewportInfo::default())).collect();
            let input = egui::RawInput { viewport_id: id, viewports, ..Default::default() };
            ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui)).textures_delta.clear();
        });
        let ctx = crate::testing::ui_context();
        ctx.set_embed_viewports(false);
        watch_input(&B, &ctx);
        let child = egui::ViewportId::from_hash_of("floating panel");
        let frame = |command: Option<egui::ViewportCommand>, main: Option<egui::ViewportCommand>| {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.ctx().show_viewport_immediate(child, egui::ViewportBuilder::default(), |ui, _| {
                    if let Some(c) = command.clone() {
                        ui.ctx().send_viewport_cmd(c);
                    }
                });
                if let Some(c) = main.clone() {
                    ui.ctx().send_viewport_cmd(c);
                }
            })
            .textures_delta
            .clear();
        };
        frame(None, None);
        assert!(B.take_handed_off().is_empty(), "nothing handed off");
        frame(Some(egui::ViewportCommand::StartDrag), None);
        assert_eq!(B.take_handed_off(), [child], "the floating window starts a move");
        assert!(B.take_handed_off().is_empty(), "taken");
        frame(Some(egui::ViewportCommand::Focus), None);
        assert!(B.take_handed_off().is_empty(), "another command");
        frame(None, Some(egui::ViewportCommand::StartDrag));
        assert!(B.take_handed_off().is_empty(), "the main window's commands are read at the frame's end");
    }

    #[test]
    fn a_focused_window_shown_in_line_is_the_shown_window() {
        use egui::{ViewportId, ViewportIdMap, ViewportInfo};
        let child = ViewportId::from_hash_of("document window");
        let info = |focused: bool, minimized: bool| ViewportInfo { focused: Some(focused), minimized: Some(minimized), ..Default::default() };
        let map = |root: ViewportInfo, window: ViewportInfo| -> ViewportIdMap<ViewportInfo> {
            [(ViewportId::ROOT, root), (child, window)].into_iter().collect()
        };
        assert_eq!(shown_window(true, &map(info(true, false), info(false, false))), Some(ViewportId::ROOT));
        assert_eq!(shown_window(false, &map(info(false, false), info(true, false))), Some(child), "the document window has the focus");
        assert_eq!(shown_window(false, &map(info(false, false), info(true, true))), None, "minimized");
        assert_eq!(shown_window(false, &map(info(false, false), info(false, false))), None, "no window has the focus");
        assert_eq!(shown_window(false, &map(info(true, false), info(false, false))), None, "the main window is not shown");
    }

    #[test]
    fn the_marked_clipboard_marks_its_calls() {
        type Seen = std::sync::Arc<Mutex<Vec<Activity>>>;
        struct Probe(Seen);
        impl Probe {
            fn see(&self) {
                self.0.lock().unwrap().push(BEACON.sample().activity);
            }
        }
        impl ClipboardBackend for Probe {
            fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
                self.see();
                Ok(0)
            }
            fn read(&mut self, _: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
                self.see();
                Ok(None)
            }
            fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
                self.see();
                Ok(None)
            }
            fn read_files(&mut self, _: usize) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
                self.see();
                Ok(None)
            }
            fn has(&mut self, _: &[&str]) -> bool {
                self.see();
                false
            }
            fn read_later(&mut self, _: &[&str], _: u64) -> Result<Option<Box<dyn FnOnce() -> Option<Flavor> + Send>>, ClipboardError> {
                self.see();
                Ok(None)
            }
            fn try_read_later(&mut self, _: &[&str], _: u64) -> Result<Option<TryLaterRead>, ClipboardError> {
                self.see();
                Ok(Some(Box::new(|| Err(ClipboardError::Other("busy".into())))))
            }
            fn process_wide(&mut self) -> Option<&mut dyn ProcessWide> {
                Some(self)
            }
            fn has_in_background(&mut self, _: &[&str]) -> bool {
                true
            }
            fn formats(&mut self) -> Vec<String> {
                vec!["text/plain".into()]
            }
            fn written_image_signature(&self) -> Option<u64> {
                Some(3)
            }
            fn take_arrived(&mut self) -> bool {
                true
            }
        }
        impl ProcessWide for Probe {
            fn written_serial(&mut self) -> u64 {
                7
            }
            fn holds_write(&mut self, _: u64) -> Option<bool> {
                self.see();
                Some(true)
            }
        }
        let seen = Seen::default();
        let mut m = Marked(Box::new(Probe(seen.clone())));
        let _ = m.write(&[]);
        let _ = m.read(&[], 0);
        let _ = m.read_image(0);
        let _ = m.read_files(0);
        let _ = m.has(&[]);
        let _ = m.read_later(&[], 0);
        // The backend's own work comes back, and its error with it.
        let work = m.try_read_later(&[], 0).ok().flatten().map(|work| work().is_err());
        assert_eq!(work, Some(true), "the backend's work is passed on");
        let shared = m.process_wide().map(|p| (p.written_serial(), p.holds_write(7)));
        assert_eq!(shared, Some((7, Some(true))), "the backend's process-wide writes are passed on");
        let rest = (m.has_in_background(&[]), m.formats(), m.written_image_signature(), m.take_arrived());
        assert_eq!(rest, (true, vec!["text/plain".to_string()], Some(3), true), "the backend's answers are passed on");
        assert_eq!(BEACON.sample().activity, Activity::None);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                Activity::ClipboardWrite,
                Activity::ClipboardRead,
                Activity::ClipboardRead,
                Activity::ClipboardRead,
                Activity::ClipboardRead,
                Activity::ClipboardRead,
                Activity::ClipboardRead,
                Activity::ClipboardRead
            ]
        );
    }

    #[test]
    fn ids_that_are_not_command_ids_are_kept_as_other() {
        let b = Beacon::new();
        b.command("file.open");
        b.command("/home/someone/private plan.vectorcraft");
        b.command(&"y".repeat(MAX_COMMAND_ID));
        b.command(&"x".repeat(MAX_COMMAND_ID + 1));
        let commands = b.recent_commands().unwrap_or_default();
        // Both are `(other)`, which moves to the end the second time.
        assert_eq!(commands, vec!["file.open".to_string(), "y".repeat(MAX_COMMAND_ID), "(other)".into()]);
    }
}
