use craft::automation::ControlChannel;
use craft::color_ui::ui::InkDecimals;
use craft::host::{AppInfo, Host, Wake};
use craft::layers::ui::filter::ObjectsSearch;
use craft::platform::clipboard::{Clipboard, ClipboardProbe, EventClipboard};
use craft::platform::clock::monotonic_ms;
use craft::theme::{MotionChoice, variant::Tone};
use craft::ui::buttons::PushButtonLook;
use craft::ui::canvas::RulerStrip;
use craft::ui::choice::{ChoiceLook, SwatchCorners};
use craft::ui::contract::{Bind, CaptionInk, GlyphColon, LinkLabelInk, LinkLabelUnderline, MoveBandCursor, QuietHeader, SectionRhythm};
use craft::ui::docking::{FloatingGroupLook, IconGroupSeparator};
use craft::ui::list::{CommandHighlight, ThumbRows};
use craft::ui::menu::{MenuTitleLook, MenuTitlePad};
use craft::ui::patterns::form_dialogs::PresetCardLook;
use craft::ui::primitives::DrawingCursorLook;
use craft::ui::runtime::cursor::{BrushTipMarks, ToolCursorSize};
use craft::ui::runtime::drag::{self, OsFiles};
use craft::ui::runtime::egui::style::EguiStyle;
use craft::ui::runtime::env::{AltCodeKeys, RootEnv, Scale, ScrubDrags, WindowKey, WordsOverride, with_env};
use craft::ui::runtime::frame::{FrameInput, FrameOutput};
use craft::ui::runtime::toast::{self, Toast};
use craft::ui::runtime::windows::WindowHost;
use craft::ui::sections::{DialogButtonLook, QuietTitleRow};
use craft::ui::shell::embed::CloseDecision;
use craft::ui::shell::{AppShell, CanvasPanel, Slot, SlotSize};
use craft::ui::style::{ModalBackdrop, TrackFill};
use craft::ui::tabs::{DocumentTabHeight, DocumentTabLook, TabCloseLook, TabTitleWidth};
use craft::ui::text::{NumberLook, NumberPrecision, NumberWheelSteps};
use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;
use vectorcraft_engine::cmd::toast::Level;

use super::caches::{CanvasCache, Perf};
use super::i18n::LangExt;
use super::services::{Services, browsable_url};
use super::state::SYSTEM_CLIPBOARD_POLL;
use super::{
    Arc, AutomationRoots, ControlRequest, Receiver, Session, UiState, VectorcraftApp, View, ViewInfo, application_frame, background, canvas, chrome,
    credits, dialogs, edits, export_progress, file_access, file_asks, fileio, font_menu, i18n, io, menus, opening, palette, panel_docking, panels,
    place, placing, plugin_runs, prefs_dialog, recovery, retype_runs, screen_color, shortcuts, theme, trace_runs, unsaved, updates_ui,
};

mod commands;
mod control;
mod files;
pub(crate) mod fonts;
mod frame;
mod input;
mod links;
mod prefs;
#[cfg(test)]
mod tests;
pub(crate) mod view;

pub(crate) use control::{DialogWork, OutsideFolders, TypedText};
pub use fonts::MAX_RECENT_FONTS;

/// VectorCraft as the framework's services know it: the settings id, the name and the version.
/// A nightly build gives its own name and feed version; the id stays the stable one, since the
/// runtime keys a theme's `[apps.<id>]` pins on it.
fn app_info() -> AppInfo {
    AppInfo { id: crate::os_window::SETTINGS_APP_ID, name: crate::os_window::name(), version: crate::os_window::version() }
}

/// Monotonic seconds of the app's clock, which recovery, the clipboard look and the frame rate
/// count in.
fn now_secs() -> f64 {
    monotonic_ms() / 1000.0
}

#[cfg(test)]
std::thread_local! {
    /// The notices [`VectorcraftApp::deliver_plugin_events`] took on this thread.
    static TAKEN_EVENT_NOTICES: std::cell::RefCell<Vec<vectorcraft_engine::plugin_events::Notice>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl VectorcraftApp {
    /// The app around `session`, reaching the platform through `services` (the clipboard, files
    /// and the like). It registers the app's icon sets, starts cataloguing the installed fonts at
    /// once, gives Data Recovery the host's store and makes a view for each open document.
    pub fn new(mut session: Session, mut services: Services) -> Self {
        session.can_invert_text_selection = services.invert_triangles.is_some();
        session.subscribe_swatch_changes();
        // Every entry point (desktop, web, tests) makes the app before its first pass.
        super::dialogs::install_catalogs();
        super::icons::register();
        craft::ui::primitives::register_app_icons(&super::cursors::CURSOR_ICONS);
        // The font menus and the first file opened need the installed fonts: catalog them now.
        vectorcraft_text::FontDb::global().scan_in_background();
        if let Some(store) = &services.recovery_store {
            session.recovery.set_store(store.clone());
        }
        // The place cursor's clicks and drags place their files through the app
        // ([`place::place_from_cursor`]).
        session.place_cursor_requests = true;
        // A script runs a slice per frame, so the window keeps drawing and Stop can be pressed.
        session.script_frames = true;
        // Plug-in events are delivered by the frame: after the work that finished in the
        // background, and at the end of the UI pass ([`VectorcraftApp::deliver_plugin_events`]).
        session.plugin_event_frames = true;
        let views = session.documents().iter().map(View::of).collect();
        let view_uids = session.documents().iter().map(|d| d.uid).collect();
        let known = session.documents().iter().map(|d| d.uid).collect();
        // Without a host clipboard (tests, the web before its host sets one) a copy's text goes out through egui, as
        // a text field's does.
        let fallback_copy = Arc::new(std::sync::Mutex::new(None));
        let clipboard = match services.clipboard.take() {
            Some(backend) => Clipboard::new(backend),
            None => {
                let copied = Arc::clone(&fallback_copy);
                Clipboard::new(EventClipboard::new(
                    || 0,
                    move |flavors: &[craft::platform::clipboard::Flavor]| {
                        let text = flavors.iter().enumerate().find(|(_, f)| f.mime == craft::platform::clipboard::TEXT);
                        if let (Some((_, f)), Ok(mut slot)) = (text, copied.lock()) {
                            *slot = Some(String::from_utf8_lossy(&f.data).into_owned());
                        }
                        Ok(text.map_or(0, |(i, _)| i))
                    },
                ))
            }
        }
        .limits(crate::sysclip::CLIPBOARD_LIMITS);
        // PLAN: the hosts (hub-w3) replace `host` with the one they build (files, settings, jobs); every frame installs it through `frame_input`.
        let host = Arc::new(Host::builder(app_info()).i18n(i18n::shared()).build());
        Self {
            session: Box::new(session),
            ui: UiState::boxed(),
            views,
            view_uids,
            clipboard_probe: None,
            clipboard,
            services,
            host,
            canvas: Box::new(CanvasCache {
                contour_fallback: false,
                contour_reduced: false,
                renderer: vectorcraft_render::Renderer::new(),
                texture: None,
                key: None,
                shown: None,
                last_ms: 0.0,
                moved: false,
                from_worker: false,
                whole_frames: false,
                view_sized_bounds: None,
                patch_renderer: None,
                reused: None,
                no_inks: None,
                isolation_frame: None,
                waits_for_still: cfg!(target_arch = "wasm32"),
                still: None,
                fill: None,
                fill_worker: None,
                worker: None,
                worker_started: false,
                slices: None,
                slice_reach: None,
                print_tiling: None,
                print_tiling_failed: None,
                print_ppd_watch: Default::default(),
                live_paint_gaps: None,
                metric_guides: None,
                guide_errors: Vec::new(),
                find_font: None,
                missing_fonts: vec![],
                hidden_chars: Default::default(),
                spelling: Default::default(),
                text_nodes: Default::default(),
                plugin_overlays: None,
                momentary: None,
                type_keys_away: Default::default(),
                hand: None,
                zoom_tool: None,
                rotate_view_tool: None,
                rotate_view_ran: false,
                selection_box: None,
                key_object_box: None,
                selection_angle: None,
                selection_page_bounds: None,
                selection_bounds: None,
                task_bar_anchor: None,
                selection_descriptions: Default::default(),
                selection_document_uid: None,
                selection_marks: None,
                object_centers: None,
                pane_memos: Default::default(),
                window_memos: Default::default(),
                content_bounds: Vec::new(),
                content_bounds_sources: Default::default(),
                variable_rows: None,
                three_d_exportable: None,
                three_d_renders: None,
                three_d_clearable: None,
                pixel_aligned: None,
                symbol_instances: None,
                plugin_keys: Default::default(),
                font_keys: Default::default(),
                stand_in_keys: Default::default(),
                placed_keys: Default::default(),
                view_moved: None,
                tool_hover: Default::default(),
                hover_cursor: None,
                hover_object: None,
                hover_outline: Default::default(),
                grab: None,
                kept_copy: false,
                moves_patterns: false,
                carry_target: None,
                drag_out: Default::default(),
                type_places: Default::default(),
                carry_cursor: None,
                last_drag: None,
                brush_rest: None,
                brush_press: false,
                escaped_press: false,
                drag_took: Vec::new(),
                screen_press: None,
                screen_sample: None,
                press_selection: None,
                pressed_at: None,
                pointer_presses_at: None,
                keys_at: None,
                type_keys_at: None,
                type_editor: None,
                typed_first_text: None,
                touch_hold: Default::default(),
                host_caps_lock: None,
                theme_handle_side: None,
                scroll_bar_strips: (0.0, 0.0),
                committed_preview: false,
                value_keys: vec![],
                value_pastes: vec![],
                value_edits: vec![],
                value_copied: None,
                value_reads: Default::default(),
                value_said: None,
                contour_edit: None,
                font_comparison: None,
                panes: Default::default(),
                windows: crate::doc_windows::Windows::new(known),
                images_with_other_art: None,
                smooth_paths: None,
                live_paint_outline: Default::default(),
                task_bar_members: Default::default(),
                multi_color: None,
                global_edit_count: None,
                shape_angle: None,
                shape_edit_target: None,
                blend_selected: None,
                selected_shapes: None,
                radius_corners: None,
                selected_rectangles: None,
                trace_presets: None,
                trace_target: None,
                attributes_info: None,
                repeater_info: None,
                repeater_make: None,
                repeater_sources: Default::default(),
                svg_info: None,
                css_shown: None,
                svg_code: None,
                artboard_thumbs: None,
                document_families: None,
                recently_added: None,
                caret_kerning: None,
                glyphs_found: None,
                glyph_form_faces: None,
                character_quads: None,
                tabs_guide_axis: None,
                appearance_summary: None,
                transparency_state: None,
                nav_region: None,
                doc_info: None,
                map_surfaces: None,
                palette: None,
                palette_options: None,
                palette_prefs: None,
            }),
            display_profile: Default::default(),
            perf: Perf::default(),
            spans: Default::default(),
            caught: Default::default(),
            dock_rt: Default::default(),
            titlebar_inset: 0.0,
            last_effect: None,
            last_pathfinder: None,
            queued_script_printers: None,
            last_filters: Default::default(),
            character_focus: None,
            run_count: 0,
            channel: None,
            deferred_control: None,
            held_set: None,
            held_before: crate::control::Hiding::default(),
            held_confirms: Vec::new(),
            dialog_work: Default::default(),
            control_rotate_press: None,
            pointer_waits: Vec::new(),
            context: 0,
            ui_ctx: None,
            #[cfg(not(target_arch = "wasm32"))]
            home_previews: None,
            #[cfg(not(target_arch = "wasm32"))]
            updates_rt: Default::default(),
            whats_new: Default::default(),
            frame_rate: Default::default(),
            hover_doc: None,
            clipboard_out: None,
            fallback_copy,
            clipboard_in: None,
            clipboard_publishing: Default::default(),
            pending_url: None,
            titlebar_from_env: None,
            desktop_keeps_frame: false,
            frame: Default::default(),
            graphics_adapter: None,
            beacon: &crate::hang_beacon::BEACON,
            place: Default::default(),
            system_paste: false,
            system_paste_at: f64::NEG_INFINITY,
            file_asks: Default::default(),
            saves: io::save::Saves::new(Wake::none()),
            original_editor: Default::default(),
            screen_pick: craft::color_ui::ui::ScreenPick::new(),
            font_watch: None,
            fonts_changed: Default::default(),
            session_fonts_seen: crate::session_fonts::changes(),
            kept_fonts: Default::default(),
            missing_fonts_notice: None,
            #[cfg(not(target_arch = "wasm32"))]
            scan_retry: Default::default(),
            font_preview_owner: None,
            background: Default::default(),
            opening: Default::default(),
            plugin_runs: Default::default(),
            placing: Default::default(),
            trace_runs: Default::default(),
            concept_runs: Default::default(),
            retype_runs: Default::default(),
            document_fonts: Default::default(),
            plate_reads: Default::default(),
            retype_scan: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            language_packs: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            font_downloads: Default::default(),
            font_library: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            fonts_panel: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            similar_fonts: Default::default(),
            autosave: Default::default(),
            recovery: Default::default(),
            closing: None,
            close_waits: Default::default(),
            closed_docs: Default::default(),
            closed_memory: Default::default(),
            prefs: None,
            applied_prefs: None,
            menus: Default::default(),
            shortcuts_dialog: None,
            shortcut_overrides: Default::default(),
            shortcuts_pinned: None,
            told: Default::default(),
            missing_font_edit_token: None,
            held: Default::default(),
            document_setup_source: None,
            edit_scopes: Default::default(),
            corner_edit: None,
            edit_previews: Default::default(),
            text_preview: false,
            settled_previews: Default::default(),
            command_dialog: Default::default(),
            effect_dialogs: Default::default(),
            three_d_dialog: None,
            three_d: Default::default(),
            export_as_scope: None,
            export_dialogs: Default::default(),
            cut_dialog: None,
            canceled_cut_worker: None,
            package_document: None,
            web_export: Default::default(),
            flattener_preview: Default::default(),
            flatten_dialog: Default::default(),
            print_dialog: Default::default(),
            save_pdf: None,
            pdf_checks_settling: Default::default(),
            object_dialogs: Default::default(),
            color_dialogs: Default::default(),
            plugin_dialog: None,
            addon_panels: Default::default(),
            addon_dialogs: Default::default(),
            spelling: None,
            char_style_preview: Default::default(),
            para_style_preview: Default::default(),
            justification: None,
            warichu: None,
            bullets_preview: Default::default(),
            pending_paste: None,
            link_asks: None,
            ime_marked: None,
            ime_context: Default::default(),
            prefs_changed: false,
            touch_screen: false,
            automation_roots: None,
            outside: Default::default(),
            confined_drop: None,
            #[cfg(not(target_arch = "wasm32"))]
            agents: None,
            #[cfg(not(target_arch = "wasm32"))]
            apple_events: Default::default(),
            pending_plugin_install: None,
            pending_profile_open: None,
            queued_profile_opens: Default::default(),
            import_opens: Default::default(),
            pen_end: Default::default(),
            ticked_pass: None,
            #[cfg(not(target_arch = "wasm32"))]
            font_folder_warnings_shown: 0,
            #[cfg(any(test, feature = "testing"))]
            now_override: None,
            #[cfg(any(test, feature = "testing"))]
            clock_origin: craft::ui::runtime::motion::now(),
            #[cfg(any(test, feature = "testing"))]
            fail_next_tool_choice: None,
            held_tool: Vec::new(),
            held_switches: Default::default(),
        }
    }

    /// Returns the app from [`Self::new`] in a box. The caller keeps the app without storing it in its own stack frame.
    /// Constructing the app still puts `session` and the app on the stack.
    #[inline(never)]
    pub fn boxed(session: Session, services: Services) -> Box<Self> {
        Box::new(Self::new(session, services))
    }

    /// Answers the control channel whose requests arrive on `rx`.
    pub fn with_control(mut self, rx: Receiver<ControlRequest>) -> Self {
        self.set_control(rx);
        self
    }

    /// [`Self::with_control`] for an app that stays where it is: the app is too large to pass by value on a small stack.
    pub fn set_control(&mut self, rx: Receiver<ControlRequest>) {
        self.channel = Some(ControlChannel::new(rx));
    }

    /// Confine what the control channel does to `roots` (#832): its requests, the input it
    /// injects (in the passes that carry it) and the saves and exports they start read and write
    /// only inside them ([`file_access`]). The host's file services check every path they're given
    /// against the roots in force, and so does the engine; outside those scopes the person at the
    /// keyboard works as usual.
    pub fn with_automation_roots(mut self, roots: Option<Arc<AutomationRoots>>) -> Self {
        self.set_automation_roots(roots);
        self
    }

    /// [`Self::with_automation_roots`] for an app that stays where it is.
    /// `None` leaves the roots that are in force.
    pub fn set_automation_roots(&mut self, roots: Option<Arc<AutomationRoots>>) {
        let Some(roots) = roots else { return };
        self.automation_roots = Some(roots);
        self.check_file_services();
    }

    /// Lets agents into this window while the person lets them use it (“Let AI agents use this
    /// window”, or with the `AI-MCP` flag the ArtCraft Launcher's switch; [`crate::agents`]): their requests, the input they inject and the saves they start read and
    /// write only inside the agent folders, as with [`Self::with_automation_roots`].
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_agents(mut self, agents: crate::agents::Agents) -> Self {
        self.set_agents(agents);
        self
    }

    /// [`Self::with_agents`] for an app that stays where it is.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_agents(&mut self, agents: crate::agents::Agents) {
        self.agents = Some(Box::new(agents));
        self.check_file_services();
    }

    /// The roots of a window started with `--control` and without folders: any file while the person has “Let agents use
    /// files outside their folders” on, and none once it is off.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn any_file_roots(&self) -> Arc<AutomationRoots> {
        self.agents.as_ref().map_or_else(AutomationRoots::none, |agents| agents.any_file())
    }

    /// Has the host's file services check every path against the roots in force ([`file_access`]), and
    /// `open_reader` the real path of the file it opened too.
    fn check_file_services(&mut self) {
        let s = &mut self.services;
        if let Some(read) = s.read.take() {
            s.read = Some(Box::new(move |p: &str| file_access::check_read(p).and_then(|()| read(p))));
        }
        if let Some(open) = s.open_reader.take() {
            // A link put in the file's place after its path was checked is checked where it leads.
            let checked = |file: crate::OpenedFile| file_access::check_read_opened(file.real.as_deref()).map(|()| file);
            s.open_reader = Some(Box::new(move |p: &str| file_access::check_read(p).and_then(|()| open(p)).and_then(checked)));
        }
        if let Some(open) = s.open_source.take() {
            s.open_source = Some(Box::new(move |p: &str| {
                file_access::check_read(p).map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e))?;
                open(p)
            }));
        }
        if let Some(read_head) = s.read_head.take() {
            s.read_head = Some(Box::new(move |p: &str, max: usize| file_access::check_read(p).and_then(|()| read_head(p, max))));
        }
        if let Some(mut write) = s.write.take() {
            s.write = Some(Box::new(move |p: &str, b: &[u8]| file_access::check_write(p).and_then(|()| write(p, b))));
        }
        if let Some(write) = s.write_shared.take() {
            s.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| file_access::check_write(p).and_then(|()| write(p, b))));
        }
        if let Some(write) = s.write_new.take() {
            s.write_new = Some(Arc::new(move |p: &str, b: &[u8]| file_access::check_write(p).and_then(|()| write(p, b))));
        }
        if let Some(stream) = s.stream_shared.take() {
            s.stream_shared = Some(Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
                file_access::check_write(p).and_then(|()| stream(p, fill))
            }));
        }
        // Edit Original and Show in Folder hand a file to another app: only one automation may read.
        for service in [&mut s.open_file, &mut s.reveal] {
            if let Some(mut open) = service.take() {
                *service = Some(Box::new(move |p: &str| file_access::check_read(p).and_then(|()| open(p))));
            }
        }
    }

    /// The folders this pass may read and write: the automation roots while the pass carries
    /// input the control channel injected, or while the drag session still holds files the OS
    /// dropped in such a pass; anywhere otherwise.
    pub(crate) fn automation_scope(&self, ctx: &egui::Context) -> Option<Arc<AutomationRoots>> {
        (WindowHost::of(ctx).injected_pass() || self.confined_drop.is_some()).then(|| self.dialog_roots()).flatten()
    }

    /// Keeps the files the OS dropped in a pass that carries injected input until the drag session
    /// lets them go: it delivers them in a later pass, after their target is resolved, and
    /// [`Self::automation_scope`] confines every pass until then.
    fn note_confined_drop(&mut self, ctx: &egui::Context) {
        if self.automation_roots.is_none() {
            return;
        }
        let held = || drag::active::<OsFiles>(ctx);
        if WindowHost::of(ctx).injected_pass() && ctx.input(|i| !i.raw.dropped_files.is_empty()) {
            self.confined_drop = held();
        } else if let Some(dropped) = &self.confined_drop
            && !held().is_some_and(|now| Arc::ptr_eq(&now, dropped))
        {
            self.confined_drop = None;
        }
    }
}

/// eframe isn't a dependency of this crate (the host owns the event loop); these entry points are
/// called from the host's `eframe::App` impl through `embed`'s hooks.
impl VectorcraftApp {
    /// Seconds on the app's clock: the monotonic clock, or the time a test set in `now_override`.
    pub(crate) fn now(&self) -> f64 {
        #[cfg(any(test, feature = "testing"))]
        if let Some(now) = self.now_override {
            return now;
        }
        now_secs()
    }

    /// The app's clock as an instant, which the control channel times requests and captures with:
    /// [`motion::now`](craft::ui::runtime::motion::now), or `now_override` seconds after the app was
    /// made when a test set it.
    pub(crate) fn instant(&self) -> craft::ui::runtime::motion::Instant {
        #[cfg(any(test, feature = "testing"))]
        if let Some(now) = self.now_override {
            return self.clock_origin + std::time::Duration::from_secs_f64(now.max(0.0));
        }
        craft::ui::runtime::motion::now()
    }

    /// Applies the work that finished off the UI thread. It stays pending while a script runs, since
    /// every change to the documents ends in a busy error until the script ends. Plug-in worker runs
    /// are still read then, so Cancel and their time budgets still end them ([`plugin_runs::poll`]).
    /// Returns whether plug-in event delivery needs a repaint.
    pub(crate) fn poll_finished_work(&mut self) -> bool {
        if self.session.script_running() {
            plugin_runs::poll(self);
            #[cfg(not(target_arch = "wasm32"))]
            placing::note_waiting_updates(self);
            return false;
        }
        background::poll(self);
        opening::poll(self);
        plugin_runs::poll(self);
        trace_runs::poll(self);
        crate::panels::concept_vector::poll(self);
        #[cfg(not(target_arch = "wasm32"))]
        crate::panels::three_d::poll_material_source(self);
        placing::poll(self);
        crate::panels::separations::reads::poll(self);
        // Before the search done as well: a marquee's result is not for a scan mode that another tool ended.
        crate::panels::retype::scan::sync(self);
        retype_runs::poll(self);
        crate::panels::retype::scan::sync(self);
        crate::panels::retype::similar::poll(self);
        // The handlers' time counts toward the frame-time sample, as the delivery after the UI
        // pass does.
        let t0 = monotonic_ms();
        let pending = self.deliver_plugin_events();
        self.perf.early_events_ms += monotonic_ms() - t0;
        pending
    }

    /// The plug-in event notices this thread's apps took, for tests that check a handler ran in a
    /// pass ([`Self::deliver_plugin_events`] takes them from the session).
    #[cfg(test)]
    pub(crate) fn take_event_notices_taken() -> Vec<vectorcraft_engine::plugin_events::Notice> {
        TAKEN_EVENT_NOTICES.with(|taken| std::mem::take(&mut *taken.borrow_mut()))
    }

    /// Hands the plug-ins that react to events the changes of this frame
    /// ([`vectorcraft_engine::Session::deliver_plugin_events`]). The last warning or error a handler
    /// wrote, or the last handler failure, shows in the status bar after the plug-in's name.
    /// Returns whether the status bar changed or runnable handlers remain queued.
    fn deliver_plugin_events(&mut self) -> bool {
        let pending = self.session.deliver_plugin_events();
        let notices = self.session.take_plugin_event_notices();
        #[cfg(test)]
        TAKEN_EVENT_NOTICES.with(|taken| taken.borrow_mut().extend(notices.iter().cloned()));
        let shown = notices.into_iter().rev().find(|n| matches!(n.level, vectorcraft_plugins::LogLevel::Error | vectorcraft_plugins::LogLevel::Warn));
        let Some(mut n) = shown else { return pending };
        let name = vectorcraft_plugins::permissions::display_text(&n.name, vectorcraft_plugins::permissions::MAX_SHOWN_NAME);
        // The status is kept in English and translated when the status bar shows it, with the
        // plug-in's name kept as it is; a line the handler wrote is kept whole.
        let status = format!("{name}: {}", n.text);
        self.status(status.clone());
        if n.failure.is_some() {
            n.name = name;
            self.ui.status_plugin_event = Some((status, n));
            self.ui.status_kept = None;
        } else {
            self.ui.status_plugin_event = None;
            self.ui.status_kept = Some((String::new(), status, String::new()));
        }
        true
    }

    /// The language the UI is drawn in: the Preferences window's choice while it is open (so a
    /// change shows before OK), else the `interfaceLanguage` preference (`auto` = the system's).
    pub fn ui_language(&self) -> i18n::Lang {
        prefs_dialog::draft_language(self).unwrap_or_else(|| i18n::Lang::from_pref(&self.session.prefs.interface_language))
    }

    /// The direction the UI is laid out in: User Interface › Direction (the Preferences window's choice while it is
    /// open), where `language` takes the direction of [`Self::ui_language`].
    pub fn ui_direction(&self) -> craft::i18n::Direction {
        let choice = prefs_dialog::draft_direction(self);
        interface_direction(choice.as_deref().unwrap_or(&self.session.prefs.ui_direction), self.ui_language())
    }

    /// A window's raw input, before egui and the keys read it (the host's `raw_input_hook`).
    pub fn raw_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.raw_input_with_removed_keys(ctx, raw, |_| {});
        let modifiers = ctx.input_for(raw.viewport_id, |i| i.modifiers);
        crate::canvas::value_box::note_keys(self, ctx, raw, modifiers);
    }

    /// Prepares input before Windows clipboard routing and reports the indices of removed keys.
    pub fn raw_input_with_removed_keys(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput, removed: impl FnMut(usize)) {
        // AppKit consumes the key-down and winit can already have queued its key-up.
        // Poll before the runtime orders the press and release in this frame's input.
        if let Some(menu) = self.services.native_menu.as_mut() {
            menu.poll(ctx);
        }
        // Before any of its keys is taken out.
        menus::model::note_input(self, raw);
        crate::doc_windows::note_input(self, ctx, raw);
        crate::type_editing::keep_layout_text(self, ctx, raw, removed);
        self.check_text_pastes(ctx, raw);
    }

    /// Saves the input that reached the Windows router's output, before the runtime filters it.
    #[cfg(any(windows, test))]
    pub fn remember_routed_value_input(ctx: &egui::Context, raw: &egui::RawInput) {
        let mut raw = raw.clone();
        let (time, modifiers) = ctx.input_for(raw.viewport_id, |input| (input.time, input.modifiers));
        raw.time.get_or_insert_with(|| time + f64::from(raw.predicted_dt));
        ctx.data_mut(|data| data.insert_temp(egui::Id::unique("vectorcraft.value-box.routed"), (raw, modifiers)));
    }

    /// What the runtime gets before each frame, from `embed::before_input`: the commands the last
    /// frame fired that did not run in its passes ([`Self::run_key_fired_in_pass`]) run first, so
    /// the input reflects them; then the theme, the scale, the zoom
    /// stops and the scrub choice from the preferences, the command states and the host with
    /// the interface language.
    pub fn frame_input(&mut self, out: FrameOutput) -> FrameInput {
        let t0 = monotonic_ms();
        // Every pass of the frame before has run, a rerun its end-of-pass hooks asked for included.
        self.spans.publish();
        let input = self.frame_input_work(out);
        self.spans.next_input_ms = monotonic_ms() - t0;
        self.spans.input_runs += 1;
        input
    }

    /// [`Self::frame_input`]'s work.
    fn frame_input_work(&mut self, out: FrameOutput) -> FrameInput {
        self.session.can_invert_text_selection = self.services.invert_triangles.is_some();
        // Paste's state for the first frame's paste events, which come before the tick first reads the clipboard.
        // While the probe thread answers, the tick never sets `system_paste_at`, so a running probe skips this too.
        if self.system_paste_at == f64::NEG_INFINITY && self.services.clipboard_probe.is_none() && self.clipboard_probe.is_none() {
            self.system_paste = self.session.clipboard.is_empty() && self.session.active().is_some() && self.system_clipboard_pasteable();
        }
        // The output collects every pass of the last frame, so each fired command runs once here
        // whatever number of passes fired it.
        if let Some(ctx) = self.ui_ctx.clone() {
            for fired in &out.fired {
                shortcuts::run_fired(self, &ctx, fired);
            }
            for fired in &out.dimmed {
                shortcuts::run_dimmed(self, &ctx, fired);
            }
            self.canvas.typed_first_text = None;
            menus::model::refresh_for_frame(self, &ctx);
        }
        font_menu::end_previews(self, &out.ended_previews);
        edits::end_removed(self, &out.removed_gestures);
        crate::panels::three_d::end_removed(self, &out.removed_gestures);
        dialogs::three_d::sync_graphics_source(self);
        let lang = self.ui_language();
        if self.host.lang() != lang {
            self.host = Arc::new(self.host.with_lang(lang));
            if let Some(ctx) = &self.ui_ctx {
                crate::ui_fonts::follow_language(ctx, lang);
            }
        }
        let native_ppp = self.ui_ctx.as_ref().map_or(1.0, |ctx| ctx.pixels_per_point() / ctx.zoom_factor());
        // The canvas steps through the zoom stops of the current window's display.
        // The runtime mirrors the interface, egui's own widgets included, when the root runs right to left.
        let canvas = self.canvas_of(None);
        let is_large = !canvas.is_infinite() && self.session.active().is_some_and(|d| d.doc.is_large_canvas());
        let mut root = root_env(&self.session.prefs, native_ppp, self.print_ppi()).direction(self.ui_direction());
        root.values.set(theme::active_look(&self.session.prefs, self.ui_ctx.as_ref()));
        // The current window's document sets the zoom range: an infinite or Large Canvas zooms further.
        if canvas.is_infinite() || is_large {
            root.values.set(view::zoom_scheme(self.print_ppi(), native_ppp, canvas, is_large));
        }
        FrameInput::new(root).commands(menus::model::command_input(self)).host(self.host.clone())
    }

    /// What the window's close button (or the system quitting the app) does, from `embed::logic`:
    /// it waits for a running script to be asked and for a file dialog's sheet. While files are being
    /// written in the background the window stays, and Quit goes on in a later frame
    /// ([`unsaved::pump_waiting`]). It then applies a Shape Builder merge being computed and asks
    /// about unsaved documents. With nothing to ask, the window closes and no recovery copies are
    /// left behind. After Quit Without Waiting it closes at once and the copies stay.
    pub fn close_decision(&mut self) -> CloseDecision {
        if self.close_waits.quit_now() {
            return CloseDecision::Close;
        }
        if self.close_waits.unseen() {
            return CloseDecision::Hold;
        }
        if self.session.script_running() {
            dialogs::script_run::ask_to_close(self);
            return CloseDecision::Hold;
        }
        if self.file_sheet_open() {
            self.status(file_asks::busy());
            return CloseDecision::Hold;
        }
        if unsaved::quit_waits(self) {
            return CloseDecision::Hold;
        }
        unsaved::finish_tool_edit(self);
        if unsaved::any_dirty(self) {
            if let Err(e) = unsaved::close_all(self, "quit") {
                self.status(e);
            }
            return CloseDecision::Hold;
        }
        vectorcraft_engine::cmd::recovery::forget_all(&mut self.session);
        CloseDecision::Close
    }

    /// Background work, once per frame from eframe's `logic` (full or hidden): control requests,
    /// background saves/exports/opens, plug-ins, recovery, font and clipboard polls. It reads
    /// only viewport state from `ctx.input`, never events or `i.time`: a hidden window's `logic`
    /// leaves the last shown frame's input in place.
    ///
    /// A bug that panics costs one frame's work and shows an error, instead of closing the app
    /// with unsaved work.
    pub fn tick(&mut self, ctx: &egui::Context) {
        let confined = self.automation_scope(ctx);
        if let Err(msg) = file_access::confine(confined.as_ref(), || vectorcraft_engine::guard::catch_panic_unlogged(|| self.tick_frame(ctx))) {
            self.caught_panic(&msg);
        }
    }

    /// Takes the answers that the native file panels gave in this frame, with the versions of the files they name, and
    /// goes on with the saves among them. The host calls it once the panels are shown: a program that writes such a
    /// file before the next [`Self::tick`] then does not get its version replaced. A panic is handled as in `tick`.
    ///
    /// The frame is drawn by then. When a panel answered, a save went on or the status changed, this asks for the next
    /// frame, which goes on with the other answers and shows what became of the save.
    pub fn take_file_answers(&mut self, ctx: &egui::Context) {
        let confined = self.automation_scope(ctx);
        // A panic that comes back in each frame gives the same text again, which asks for no more frames.
        let shown = self.ui.status.clone();
        let mut changed = false;
        let taken = file_access::confine(confined.as_ref(), || {
            vectorcraft_engine::guard::catch_panic_unlogged(|| {
                changed |= file_asks::take_answers(self);
                changed |= io::save::pump(self, ctx);
            })
        });
        if let Err(msg) = taken {
            self.caught_panic(&msg);
        }
        if changed || self.ui.status != shown {
            ctx.request_repaint();
        }
    }

    /// [`Self::tick`]'s work.
    fn tick_frame(&mut self, ctx: &egui::Context) {
        self.drop_formats_after_direct_editor_copy(ctx);
        self.ticked_pass = Some(ctx.cumulative_pass_nr());
        if ctx.current_pass_index() == 0 {
            self.perf.early_events_ms = 0.0;
            self.session.begin_plugin_event_frame();
        }
        let lang = self.ui_language();
        i18n::set_current(lang);
        // The engine gives new type the Japanese defaults while the UI is in Japanese.
        if self.session.ui_language.as_deref() != Some(lang.code()) {
            self.session.ui_language = Some(lang.code().to_string());
        }
        // Monotonic host time, never egui's `InputState::time`: a hidden window's `logic` replays
        // the last shown pass's time, freezing recovery, clipboard polling and deadlines. Tests
        // inject a clock to drive idle scheduling deterministically.
        let now = self.now();
        self.perf.fps = self.frame_rate.frame(now, self.perf.frame_ms / 1000.0);
        self.sync_views();
        crate::closed_memory::release(self, ctx);
        self.canvas.selection_descriptions.retain(|uid, _| self.view_uids.contains(uid));
        // With no document open too, so closing the last one stops the host reading the tablet. A
        // held press, whose previews change the document each frame, keeps what it was told.
        if self.canvas.grab.is_none() {
            crate::stylus::sync_pen_use(self);
        }
        // A document that moved between the main window and a floating OS window, or opened, takes
        // the density of the display that shows it.
        self.settle_screen_ppi_if_changed();
        self.refresh_replace_font_warning(false);
        updates_ui::tick(self, ctx);
        // Read the system clipboard only when that alone decides whether Paste is enabled. A
        // background thread reads it where the host gives one (an unresponsive owner must never
        // stall the frame loop); otherwise, or once that thread is gone, it is read here, at most a
        // few times a second (opening it locks it against other apps on some systems).
        let wanted = self.session.clipboard.is_empty() && self.session.active().is_some();
        if let Some(make) = self.services.clipboard_probe.take() {
            let repaint = ctx.clone();
            self.clipboard_probe = ClipboardProbe::start(make, PASTE_ORDER.to_vec(), Wake::new(move || repaint.request_repaint()));
        }
        if let Some(pasteable) = self.clipboard_probe.as_mut().and_then(|p| p.pasteable(wanted)) {
            self.system_paste = pasteable;
        } else if !(0.0..SYSTEM_CLIPBOARD_POLL).contains(&(now - self.system_paste_at)) {
            self.clipboard_probe = None;
            self.system_paste_at = now;
            self.system_paste = wanted && self.system_clipboard_pasteable();
        }
        if self.font_watch.is_none() {
            self.watch_fonts(ctx);
        }
        self.retry_font_scan(ctx, now);
        self.follow_fonts();
        #[cfg(not(target_arch = "wasm32"))]
        crate::font_library::poll(self, ctx, now);
        file_asks::poll(self);
        io::save::pump(self, ctx);
        // A Paste the host read before this frame's formats were written must still wait for
        // them, even if the worker below finishes them during this same tick.
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("clipboard.pending-at-tick"), self.clipboard_publishing.is_pending()));
        screen_color::tick(self, ctx);
        crate::color_fields::begin_frame(self, ctx);
        let script_was_running = self.session.script_running();
        let filter_was_running = plugin_runs::any_running(self);
        // Once a frame: work that finishes during a frame's first pass is applied in the next frame, not in a second
        // pass of this one.
        if ctx.current_pass_index() == 0 && self.poll_finished_work() {
            ctx.request_repaint();
        }
        crate::script_runs::poll(self);
        // Apply the work that waited for the script in the frame it ended in.
        if script_was_running && !self.session.script_running() {
            self.follow_fonts();
            if self.poll_finished_work() {
                ctx.request_repaint();
            }
        }
        self.wake_deferred_fonts(ctx, filter_was_running);
        if ctx.current_pass_index() == 0 {
            unsaved::pump_waiting(self, ctx);
        }
        // A panel's, a dialog's or the text input's commit journaled in the frame before.
        crate::panels::actions::after_journaled_edit(self);
        // A change to the document the Home screen covers, made by work that finished this frame or outside a command
        // (a synchronous place, a background job), shows the document before the frame is drawn.
        crate::menus::reveal_covered_changes(self);
        // A selection made on the canvas drops the rows picked in the Links panel, which may be closed.
        crate::panels::links::drop_stale_picks(self);
        // So does a graphic deleted outside a command (a script), with the 3D and Materials panel closed.
        crate::panels::three_d::drop_stale_pick(self);
        crate::scripts_menu::poll(self, ctx);
        // A palette event whose run starts on the next frame. While a run goes on, the block below
        // asks for its frames, and a run that waits for the person goes on at their next input. An
        // event that waits for an open undo group asks for no frame; the pass that ends the group
        // asks for the next one (`ui_frame`). Nor does one that waits for the installed fonts: the
        // end of their scan asks for it (`watch_fonts`).
        if crate::script_palettes::can_start(self) {
            ctx.request_repaint();
        }
        if self.session.script_running()
            && !crate::script_runs::waiting_for_print(self)
            && !self.session.script_waiting()
            && self.session.script_dialog().is_none()
            && self.session.script_window().is_none()
            && self.session.script_picker().is_none()
        {
            // A script in `$.sleep` goes on when its time is up; until then the app can idle. A
            // script at a file dialog goes on when the dialog answers, and `file_asks::poll` looks
            // for that. A script at its ScriptUI dialog goes on when the dialog gives it an event.
            match self.session.script_sleep_left() {
                Some(left) => ctx.request_repaint_after(left),
                None => ctx.request_repaint(),
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.tick_link_updates(ctx, now);
        // The web app has no link watch worker and no files to read: View › Show Missing Links
        // marks again here whenever the art changed, so artwork shown or restored is marked too.
        #[cfg(target_arch = "wasm32")]
        if self.session.mark_missing_links_in_place() {
            ctx.request_repaint();
        }
        if !self.background.idle()
            || self.close_waits.any()
            || self.background.looking_up()
            || !self.opening.pending.is_empty()
            || !self.opening.converting.is_empty()
            || io::save::checks_pending(self)
            || plugin_runs::any_pending(self)
            || !self.placing.idle()
            || !self.trace_runs.running.is_empty()
            || self.retype_runs.running.is_some()
            || self.concept_runs.busy()
            || crate::panels::retype::similar::busy(self)
        {
            // Keep the status bar's progress moving and pick the result up when it arrives.
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        // The copies written below hold type laid out in the fonts now.
        self.session.poll_fonts();
        if let Some(wait) = recovery::frame(self, now) {
            // The timer and heartbeat run in an idle window too.
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
        if let Some(wait) = crate::autosave::frame(self, now) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
        crate::keymap::note_os(ctx);
        prefs_dialog::apply_runtime(self, ctx);
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::agents::sync(self, ctx);
            // Before the control requests, which may start another script once one ended.
            crate::apple_events::poll(self, ctx);
        }
        self.run_control(ctx);
        crate::addons::select::link_status::refresh(self, now);
        // Plug-ins loading on other threads since launch install as their loads finish; until then
        // the host keeps coming back to look again, and once more when the last one installs, for
        // what waits for them. They install after the control requests are drained, so the frame
        // after the last one opens the files held for them (the desktop app does that before this
        // pass) before a control request waiting for them runs.
        // A Language pack installed or removed lays the documents out again; while one downloads
        // the host keeps coming back to look.
        if self.session.poll_language_packs() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        // Type measured before the fonts changed is laid out again once nothing is under way in
        // its document. What it waits for ends with input or a command, each of which brings a
        // frame, so a wait asks for none.
        let (_, selection) = self.session.poll_fonts_with_warning();
        let warnings: Vec<&str> = selection.into_iter().chain(self.session.take_type_wrap_warning()).collect();
        if !warnings.is_empty() {
            self.status_with_command_warnings(&warnings);
        }
        // Repeaters whose boundary draws a plug-in effect follow a plug-in installed or removed the
        // same way. One that installs below is followed in the frame it asks for.
        self.session.poll_plugin_art();
        crate::language_packs::tick(self, ctx);
        #[cfg(not(target_arch = "wasm32"))]
        crate::panels::fonts::tick(self);
        if self.session.plugins_loading() {
            if self.session.poll_plugin_loads() {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            } else {
                ctx.request_repaint();
            }
        }
        panel_docking::check_switched_strips(self);
        // In the next frame's first pass, as production's one-pass frames did: a second pass of the frame that asked
        // for it (one a background run's result can bring) doesn't open it early.
        if ctx.current_pass_index() == 0
            && let Some(u) = self.pending_url.take()
        {
            self.open_pending_url(ctx, u);
        }
        self.flush_clipboard_out();
        self.drain_inbox();
        // An action playing at Step by Step or Pause For runs its next step when it is due, after
        // the control requests and opened files above: a Stop or a document switch they bring
        // comes first.
        if let Some(wait) = crate::panels::actions::tick_playback(self, now) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
        crate::panels::action_studio::advance_playback(self, ctx, now);
        // A `prefs.reset` run in this frame outside `Self::run` (a script's, say): the pass that follows draws the
        // reset rows.
        prefs_dialog::apply_prefs_resets(self);
        // And an export preset deleted outside `Self::run` is applied nowhere.
        panels::asset_export::drop_deleted_presets(self);
        // Interface state loaded or merged from another window this frame brings its workspace's units and options.
        crate::workspaces::sync_options(self);
        panels::transform::sync_size_units(self);
        // Last, so the messages of this frame count as the start's while its work goes on.
        crate::start_notices::poll(self);
    }

    /// A document that opened, closed or became active since Home was chosen replaces it.
    pub(crate) fn clear_stale_home(&mut self) {
        if self.ui.home.is_some_and(|key| key != menus::home_key(self)) {
            self.ui.home = None;
        }
    }

    /// The canvas panel's body: the document tabs, then the canvas (a pane for each document while
    /// Window › Arrange › Tile is on) and the isolation bar over it. While the current document is
    /// in a floating window, the tab strip's document draws as a pane.
    pub(crate) fn canvas_area(&mut self, ui: &mut egui::Ui) {
        self.clear_stale_home();
        application_frame::float_documents(self, ui);
        if application_frame::see_through(self) && !menus::home_showing(self) {
            #[cfg(not(target_arch = "wasm32"))]
            canvas::pause_home_previews(self, ui);
            application_frame::empty_middle(self, ui);
            return;
        }
        let opening = !self.opening.pending.is_empty();
        let presenting = self.ui.presenting();
        let large_tabs = self.session.prefs.large_tabs;
        // The tab strip and the document are two closures of one panel: they take the app in
        // turn, and a borrow that fails (a closure re-entered) skips its part.
        let app = std::cell::RefCell::new(self);
        CanvasPanel::new()
            .opening(opening)
            .large_tabs(large_tabs)
            .tabs(|ui, _cx| {
                if !presenting && let Ok(mut app) = app.try_borrow_mut() {
                    chrome::doc_tabs(&mut app, ui);
                }
            })
            .show(ui, |ui, _cx| {
                let Ok(mut app) = app.try_borrow_mut() else { return };
                let app: &mut VectorcraftApp = &mut app;
                app.canvas.windows.area = Some(ui.available_rect_before_wrap());
                let floats = crate::doc_windows::current_floats(app);
                // The current window's body is in its floating window, drawn after this pane: the pane's drop catcher
                // waits for it ([`crate::doc_windows::show`]).
                app.canvas.panes.drops = floats.then(Vec::new);
                // What stops here leaves the tabs, which still lead to the other documents.
                crate::caught::dock_part(app, ui, crate::doc_windows::BODY_PART, |app, ui| app.canvas_body(ui, floats));
            });
    }

    /// The canvas panel's body under the document tabs. `floats` is whether the current document is in a floating
    /// window. A document that keeps panicking stops alone, and the other tiled panes go on.
    fn canvas_body(&mut self, ui: &mut egui::Ui, floats: bool) {
        // Tiled panes and a floating document do not draw through `canvas::show`.
        canvas::end_released_trace_hold(self, ui.ctx());
        let tiled = canvas::tiled_area(self, ui);
        #[cfg(not(target_arch = "wasm32"))]
        if tiled || floats {
            canvas::pause_home_previews(self, ui);
        }
        let part = crate::doc_windows::docked_part(self);
        if tiled {
            crate::caught::over_part(self, ui, &part, |app, ui| app.canvas_bars(ui, floats));
            return;
        }
        crate::caught::dock_part(self, ui, &part, |app, ui| {
            if floats {
                let rect = ui.available_rect_before_wrap();
                if let Some(w) = crate::doc_windows::tab_window(app)
                    && canvas::pane(app, ui, w, rect)
                {
                    crate::doc_windows::show_window(app, w);
                }
            } else {
                canvas::show(app, ui);
            }
            app.canvas_bars(ui, floats);
        });
    }

    /// The bars over the current document's canvas ([`chrome::canvas_bars`]) while the canvas panel shows it. `floats` is
    /// as in [`Self::canvas_body`].
    fn canvas_bars(&mut self, ui: &mut egui::Ui, floats: bool) {
        if !self.ui.presenting() && !floats && !menus::home_showing(self) {
            chrome::canvas_bars(self, ui);
        }
    }

    /// Lay out the whole window, once per pass. The guard ([`Self::guarded_pass`]) confines a pass
    /// that carries injected input to the automation roots and turns a panic into an error message.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let pass_t0 = monotonic_ms();
        if ctx.current_pass_index() == 0 && self.ticked_pass != Some(ctx.cumulative_pass_nr()) {
            self.perf.early_events_ms = 0.0;
        }
        // Floating document windows draw inside this pass, so only the last pass's canvases count.
        self.spans.next_dock_ms = 0.0;
        self.spans.next_canvas.clear();
        self.adopt_context(&ctx);
        updates_ui::frame_drawn(self, &ctx);
        self.note_confined_drop(&ctx);
        self.guarded_pass(ui, Self::whole_pass);
        // After the pass's UI, which reads whether the pass carries injected input.
        self.poll_input(&ctx);
        self.end_pass_spans(&ctx, pass_t0);
    }

    /// The pass [`Self::ui`] guards: the input, the window ([`Self::ui_frame`]) and what follows from them.
    fn whole_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.handle_input(&ctx);
        if cfg!(target_arch = "wasm32") {
            crate::ui_fonts::retry_failed_languages(&ctx, i18n::served_faces());
        }
        let pass = self.ui_frame(ui);
        self.window_keys(&ctx);
        // The commands this pass's keys fired run after the window's own keys, as they did in the next frame,
        // and the pass egui runs again shows what they did. A Copy among them publishes its text now.
        self.run_key_fired_in_pass(&ctx);
        dialogs::script_run::ask_print_over_text(self, &ctx);
        self.flush_clipboard_out();
        self.note_presented(&ctx, pass);
        self.note_paste_origin(&ctx);
        io::save::after_ui(self, &ctx);
        // A font folder problem that a font lookup found, in this pass or before, shows in
        // the status bar once, in the next frame.
        #[cfg(not(target_arch = "wasm32"))]
        if vectorcraft_text::font_folder_warning_count() > self.font_folder_warnings_shown {
            self.report_font_folder_warnings(vectorcraft_text::font_folder_warnings());
            ctx.request_repaint();
        }
        // What the canvas, a panel, a dialog or a window key changed in this pass reaches
        // the plug-ins that react to it now, since an idle app draws no further frame; a
        // line a handler wrote shows in the next one. The handlers' time counts toward the
        // frame-time sample of a pass egui presents.
        let t0 = monotonic_ms();
        if !self.session.script_running() && self.deliver_plugin_events() {
            ctx.request_repaint();
        }
        if !ctx.will_discard() {
            self.perf.frame_ms += monotonic_ms() - t0;
        } else {
            self.perf.early_events_ms += monotonic_ms() - t0;
        }
    }

    /// Adds this pass's time and its requests to discard a pass to its frame's, which the next
    /// [`Self::frame_input`] publishes. A request egui's pass limit denies is listed too.
    fn end_pass_spans(&mut self, ctx: &egui::Context, pass_t0: f64) {
        let spans = &mut self.spans;
        if ctx.current_pass_index() == 0 {
            spans.next_passes_ms = 0.0;
            spans.next_discard_reasons.clear();
        }
        spans.next_passes = ctx.current_pass_index() + 1;
        spans.next_passes_ms += monotonic_ms() - pass_t0;
        spans.next_discard_reasons.extend(ctx.output(|o| o.request_discard_reasons.iter().map(discard_reason).collect::<Vec<_>>()));
        spans.next_accesskit = ctx.with_accesskit_parents(|_| ()).is_some();
    }

    /// [`Self::ui`]'s work, inside its guard: the window's shell with its bars and the panels and
    /// canvas, then the windows, dialogs and messages over them → the pass's start time and whether
    /// an action playing waits for it to show its last step, for [`Self::note_presented`].
    fn ui_frame(&mut self, ui: &mut egui::Ui) -> (f64, bool) {
        let ctx = ui.ctx().clone();
        // A copy made by injected input is not the user's: the clipboard keeps it inside the app.
        self.clipboard.set_synthetic(WindowHost::of(&ctx).injected_pass());
        // A modal window opened between passes (the macOS menu bar, automation) closes the popups before they draw.
        panel_docking::close_overlays_for_modal(self, &ctx);
        // Whether an action playing waits for this pass to show its last step.
        let step_held = crate::panels::actions::playback_held(self);
        let t0 = monotonic_ms();
        let status = self.ui.status.clone();
        panels::library_panel::tidy(self);
        panels::plugin_panel::tidy(self);
        chrome::note_status_before_work(self);
        let given = application_frame::shell_mode(self);
        let control_bar_drawn = chrome::control_bar_place(&self.ui);
        let mut control_bar_place = control_bar_drawn;
        // PLAN: assumed `chrome::window_title(&VectorcraftApp) -> String` (shell-01 A1 names the call, no row gives its signature; shell-w9).
        let window_title = chrome::window_title(self);
        let shell = AppShell::new(WindowKey::main())
            .title_bar_if(application_frame::app_bar_shows(self), |app| chrome::title_version(app, &ctx), chrome::app_bar)
            .options_bar(
                self.ui.control_bar,
                |app| chrome::control_version(app, &ctx),
                |ui, _cx, app: &mut VectorcraftApp| {
                    chrome::control_bar(app, ui);
                },
            )
            .options_place(Bind::bound(&mut control_bar_place))
            .status(
                self.ui.status_bar || self.files_outside_folders(),
                |app| chrome::status_version(app, &ctx),
                |ui, _cx, app: &mut VectorcraftApp| {
                    if app.ui.status_bar {
                        chrome::status_bar(app, ui);
                    } else {
                        chrome::agent_files_bar(app, ui);
                    }
                },
            )
            .bottom(
                Slot::new(chrome::HINT_SLOT).visible(self.ui.help_bar),
                |app| chrome::hint_version(app, &ctx),
                |ui, _cx, app: &mut VectorcraftApp| {
                    chrome::hint_bar(app, ui);
                },
            )
            .bottom(
                Slot::new(chrome::DOCUMENT_BAR_SLOT).size(SlotSize::Content).visible(chrome::document_bar_visible(self)),
                |app| chrome::document_bar_version(app, &ctx),
                |ui, _cx, app: &mut VectorcraftApp| {
                    chrome::document_bar(app, ui);
                },
            )
            .window_title(window_title)
            .screen_mode(Bind::given(given))
            .allow_reveal(!self.ui.presenting())
            .body(|ui, cx, app: &mut VectorcraftApp| {
                let t0 = monotonic_ms();
                panel_docking::show(app, ui, cx.shell().as_ref());
                app.spans.next_dock_ms += monotonic_ms() - t0;
                crate::place::window_files(app, ui);
            });
        // The shell shows the window's dialogs under these words. Temporary: removed once the craft-libs pin includes
        // storytold/craft-libs#4891 and #5291 (`dialogs::shell_words`).
        let words = dialogs::shell_words(self).map(WordsOverride::Overlay);
        dialogs::three_d::sync_layout(self, &ctx);
        dialogs::color_picker::follow_owners(self);
        let shown = with_env(ui, |env| env.words = words, |ui| shell.show(ui, self));
        // The status bar's pointer position and timings, in the rooms the status slot left for them, in the env the slot
        // had there.
        chrome::status_readouts(self, ui);
        crate::font_studio::show(self, ui);
        chrome::keep_control_bar_place(&mut self.ui, &ctx, control_bar_drawn, control_bar_place);
        chrome::close_hidden_bar_popovers(self);
        if shown.screen_mode != given {
            self.ui.follow_screen_mode(shown.screen_mode);
        }
        // The shell's current visibility is available only after its pass, including Tab hiding.
        panels::properties::cancel_hidden_focus(self);
        crate::addons::options_focus::drop_unmet(self);
        panels::learn::locate::tidy(self, &ctx);
        crate::doc_windows::show(self, ui);
        canvas::marks::end_guide_error(self);
        export_progress::show(self, ui);
        crate::script_palettes::show(self, &ctx);
        // After every window this pass may open, and before the palette's field takes the keyboard.
        panel_docking::close_overlays_for_modal(self, &ctx);
        let drawn_document = self.session.active().map(|st| (st.uid, st.revision));
        self.pump_dialogs(&ctx);
        // The pump answered the held OKs it could: the confirms waiting on them reply before the next pass's shell
        // closes an accepted dialog.
        self.poll_held();
        // The canvas has already painted. A dialog can apply or roll back its preview
        // on the final input frame, with no further mouse movement to wake the window.
        if self.session.active().map(|st| (st.uid, st.revision)) != drawn_document {
            ctx.request_repaint();
        }
        crate::whats_new::show(self, ui);
        prefs_dialog::show(self, ui);
        crate::shortcut_editor::show(self, ui);
        credits::open_taken_link(self);
        palette::show(self, ui);
        // A shape drawn on the canvas, in a dialog or by a command in this pass shows the Transform
        // panel (Show on Shape Creation).
        panels::transform::show_on_shape_creation(self, &ctx);
        for t in self.session.take_toasts() {
            let (tone, seconds) = (tone(t.level), t.seconds as f32);
            let text = crate::i18n::toast_text(crate::i18n::current(), t);
            toast::post(&ctx, &WindowKey::main(), Toast::new(text).tone(tone).timeout(Some(seconds)));
        }
        // The menus classify this pass's clicks and keys now, after the canvas marked its own: a rerun's pass gets no
        // events, so a release read only after the frame would be lost.
        menus::model::last_press(self, &ctx);
        menus::native::sync(self, &ctx);
        // A palette event whose start failed tries again after this pass's input.
        crate::script_palettes::clear_failed_start(self, &ctx);
        // A palette event that waited for an undo group this pass ended starts its run next frame.
        if crate::script_palettes::can_start(self) {
            ctx.request_repaint();
        }
        // Only a field's commit in the pass of the press is the one it made.
        self.canvas.committed_preview = false;
        panels::properties::drop_unshown_tool_draft(self);
        panels::properties::close_hidden_popovers(self);
        panels::path_length::drop_unshown_draft(self);
        chrome::drop_unshown_dim(self, &ctx);
        self.drop_formats_after_egui_copy(&ctx);
        // A command run by a menu, panel or dialog in this pass may have queued its text copy
        // after the input. Publish it now: an idle web host may have no further frame to run it in.
        self.flush_clipboard_out();
        crate::cursors::request_busy(self, &ctx);
        crate::cursors::trim_window_images(&ctx);
        // Last, over everything: the screen colour picker's loupe and capture windows.
        screen_color::show(self, ui);
        application_frame::note_layers(self, &ctx);
        // The status bar draws before the canvas and the windows over it: a message they set or cleared shows in the
        // next pass, also when no input wakes the window.
        if self.ui.status != status {
            ctx.request_repaint();
        }
        (t0, step_held)
    }

    /// After [`Self::ui_frame`] and the commands the pass's keys fired, `pass` being the pass's start time and
    /// whether an action playing waited for it to show its last step: a pass egui will discard and rerun is not
    /// a presented frame, so it does not become the frame-time sample and does not issue a capture of what it drew.
    fn note_presented(&mut self, ctx: &egui::Context, (t0, step_held): (f64, bool)) {
        if !ctx.will_discard() {
            self.perf.frame_ms = monotonic_ms() - t0 + std::mem::take(&mut self.perf.early_events_ms);
            self.issue_captures(ctx);
            // A hidden window's pass shows nothing, so a step at Step by Step waits for a pass the user sees.
            if step_held {
                let hidden = self.viewport_hidden(ctx);
                crate::panels::actions::playback_shown(self, ctx.cumulative_frame_nr(), hidden);
            }
        }
    }
}

/// A discard request as `file:line reason`, with the file's name only, so a reply does not carry
/// the folders the app was built in.
fn discard_reason(cause: &egui::RepaintCause) -> String {
    let file = std::path::Path::new(cause.file).file_name().map_or(cause.file.into(), |name| name.to_string_lossy());
    format!("{file}:{} {}", cause.line, cause.reason)
}

/// Use the same supported scale for the interface and the canvas. Invalid saved values fall back to 100%.
fn applied_ui_scaling(saved: f64) -> f32 {
    if saved.is_finite() && saved > 0.0 { saved.clamp(0.75, 2.0) as f32 } else { 1.0 }
}

/// The interface direction for User Interface › Direction's `choice` with the interface in `lang`: `ltr` and `rtl`
/// choose it, and `language` or any other value takes `lang`'s.
pub(crate) fn interface_direction(choice: &str, lang: i18n::Lang) -> craft::i18n::Direction {
    match choice {
        "ltr" => craft::i18n::Direction::Ltr,
        "rtl" => craft::i18n::Direction::Rtl,
        _ => craft::i18n::direction(lang.code()),
    }
}

/// The root values the preferences give every frame: the theme, the interface scale (UI Scaling
/// over the display's `native_ppp`), Show Tool Tips, the zoom stops (100% at `print` screen points
/// to an inch, [`crate::state::print_ppi`]) and which drags scrub a value (Scrub Numeric Fields: the
/// side label only, or nothing) and the decimals of an ink percent (Show CMYK and Gray Percents as Whole Numbers).
/// Motion follows the system's reduced motion setting. With Contrast: System the look of an icon button that is on is
/// Standard's here: [`VectorcraftApp::frame_input`], which has the window's context, sets the one the system asks for.
pub(crate) fn root_env(prefs: &vectorcraft_engine::Prefs, native_ppp: f32, print: Option<f64>) -> RootEnv {
    root_env_for(prefs, native_ppp, print, false)
}

/// [`root_env`] with the active document's Large Canvas mode (`large`).
pub(crate) fn root_env_for(prefs: &vectorcraft_engine::Prefs, native_ppp: f32, print: Option<f64>, large: bool) -> RootEnv {
    let (theme, mode, accent) = theme::root_theme(prefs);
    let scaling = applied_ui_scaling(prefs.ui_scaling);
    let contrast = theme::contrast_choice(prefs);
    let mut root = RootEnv::new().theme(theme).mode(mode).accent(accent).contrast(contrast).tooltips(prefs.show_tool_tips);
    // Over the window's own scale: in an X11 window under GNOME or Cinnamon that scale carries the desktop's text size,
    // which stays in the interface.
    root = root.scale_over_window(Scale::new(scaling));
    // egui's own style, which scroll bars and app-drawn bodies read, follows the interface theme and not the system's.
    root.values.set(EguiStyle::Theme);
    // Painted tool cursors grow with UI Scaling only when Scale Cursor Proportional to UI is on.
    root = root.cursor_follows_zoom(prefs.scale_cursor_with_ui);
    // The interface animates unless the system asks for reduced motion. The reader the host installs tells which.
    root.motion = MotionChoice::System;
    // The Selection, Direct Selection and Hand pointers, the drawing crosshairs and the tool cursors draw in black and
    // white over the artwork in either interface theme.
    root.values.set(DrawingCursorLook::Monochrome);
    // At the framework's compact size: about as tall as the system's arrow, with whole-pixel lines at every display scale.
    root.values.set(ToolCursorSize::Compact);
    // The hand of the Hand tool, of Space and of a middle-button drag is the app's own drawing.
    root.values.set(crate::cursors::hand_pointers());
    // A brush tip too large for a cursor image, or partly under a panel, keeps its center mark in the ring's own frame.
    root.values.set(BrushTipMarks::WithRing);
    root.sizes = theme::app_sizes_for(prefs.compact_tabs);
    let brightness = theme::Brightness::parse(&prefs.ui_brightness).unwrap_or_default();
    root.set_added_icons(&crate::plugin_icons::installed(brightness));
    root.values.set(view::zoom_scheme(print, native_ppp, vectorcraft_engine::doc::CanvasKind::Standard, large));
    root.values.set(if prefs.scrub_numeric_fields { ScrubDrags::LabelOnly } else { ScrubDrags::Off });
    // Number fields as production drew them: the value and its unit one run at the start ("720 pt"), percentages
    // whole and lengths to a thousandth of a point (357.114 pt).
    root.values.set(NumberPrecision::Measured);
    root.values.set(NumberLook::Inline);
    // Ordinary number fields land on their step grid when wheeled. Explicit precision and custom steppers keep their own rules.
    root.values.set(NumberWheelSteps::Grid);
    // The canvas's rulers carry no text or page ruler markers, so their strips are the framework's slim ones.
    root.values.set(RulerStrip::Slim);
    // CMYK and Gray percents show and take up to two decimals ("74.61") in every row built on the framework's rule for
    // an ink percent: the Color panel's, the Color Picker's CMYK fields and the gradient stop pop-up's. With Show CMYK
    // and Gray Percents as Whole Numbers on, they show and take whole percents ("75").
    root.values.set(if prefs.whole_ink_percents { InkDecimals::Whole } else { InkDecimals::Hundredths });
    // Push buttons that ask for no look are filled tiles with no edge at rest, as production's were.
    root.values.set(PushButtonLook::Filled);
    // Every icon button that is on (the current tool, Snap, Guides, a panel toggle) shows production's highlight, the
    // pressed fill (`tool_active`) with no accent edge, or the accent's fill and edge with Contrast: High.
    root.values.set(theme::active_look(prefs, None));
    // A glyph that stands for a word caption ("X", "W") takes a form's colon as production drew it ("X:"); "#" and
    // the colour channel letters stay bare.
    root.values.set(GlyphColon::Form);
    // A field's label that opens its options ("Opacity:", "Stroke") reads in the normal ink, underlined, as production
    // drew it.
    root.values.set(LinkLabelInk::Neutral);
    // Its underline stands inside the label's rect, under the text, as production drew it.
    root.values.set(LinkLabelUnderline::Inside);
    // Other field labels ("X:", "Angle:", "Opacity") read in the normal ink of the values beside them, as production
    // drew them.
    root.values.set(CaptionInk::Normal);
    // Menu rows, open menu bar titles and the command palette's active row show production's hover highlight.
    root.values.set(CommandHighlight::Hover);
    // Check boxes, radio buttons and switches that are on take the accent fill with a white mark, sliders fill their
    // track to the value in the accent, and a dialog's Cancel is a filled button beside its accent answer.
    root.values.set(ChoiceLook::Fill);
    // Color swatches and the Fill and Stroke wells keep square corners, so a small sample shows its whole color.
    root.values.set(SwatchCorners::Square);
    // Floating panel groups and tool palettes are square palettes with a small shadow.
    root.values.set(FloatingGroupLook::Palette);
    root.values.set(TrackFill::Accent);
    root.values.set(DialogButtonLook::Filled);
    // The window behind a dialog keeps its colors: the dialog stands on its border and shadow, and still takes every
    // press and key.
    root.values.set(ModalBackdrop::Clear);
    // Sections stand apart with production's room around their dividers.
    root.values.set(SectionRhythm::Spaced);
    // The Properties kind line ("Ellipse") heads the sections under it, so the first draws no divider above it, as
    // production's did.
    root.values.set(QuietHeader::Heads);
    // Quiet headings (the kind line, "Ellipse Properties:") stand a line of text high over their fields, as
    // production's did.
    root.values.set(QuietTitleRow::Text);
    // Layers rows stand as production's: the thumbnail with a tight gap, 14 points of indent per level.
    root.values.set(ThumbRows::Tight);
    // The Layers Objects search field fills the filter bar up to its Filter button, as production's did.
    root.values.set(ObjectsSearch::Fill);
    // The menu bar's titles are menu rows with the control padding (`space.pad.control`) on each side of the text.
    root.values.set(MenuTitleLook::Row);
    root.values.set(MenuTitlePad::Control);
    // The title bar and the panel headers keep the arrow, over the menu titles too, as production's did.
    root.values.set(MoveBandCursor::Arrow);
    // Document tab titles use the condensed tab-title face where available. They use the label's semibold face
    // otherwise or with Regular-Width Tab Titles on. The `*` uses the title's face.
    root.values.set(DocumentTabLook::Semibold);
    root.values.set(if prefs.compact_tabs { DocumentTabHeight::Compact } else { DocumentTabHeight::Standard });
    root.values.set(if prefs.regular_width_tab_titles { TabTitleWidth::Regular } else { TabTitleWidth::Condensed });
    // A document tab's × is a small glyph that brightens under the pointer, with no fill, as production drew it.
    root.values.set(TabCloseLook::Glyph);
    // A collapsed panel column's icon groups stand apart by a hairline, as production drew them.
    root.values.set(IconGroupSeparator::Rule);
    // New Document's preset cards show blank paper on a card that rests on a tile, as production drew them.
    root.values.set(PresetCardLook::PageTile);
    // A bare Tab on the canvas, or with nothing focused, toggles the panels (`window.dock`) instead of moving focus.
    root.tab_toggles_chrome = true;
    // Escape in a text field gives up its focus, reverting any typing, so the next keys are the window's.
    root.escape_leaves_fields = true;
    // A held key repeats its command (Cmd+= keeps zooming in).
    root.shortcuts_repeat = true;
    // On Windows and Linux only the keypad digits type an Alt code, and Alt with a top-row digit stays a key press for
    // the shortcuts (macOS has no Alt codes). A keypad digit types its code also when the Type tool claims Alt with that
    // digit. On Windows the system composes keypad codes, and the app takes their digits out of the frame (the app's
    // `windows_alt_codes`).
    root.alt_code_keys = AltCodeKeys::Keypad;
    // The wheel steps a focused number field only while the pointer is over it; elsewhere it scrolls what is under the
    // pointer.
    root.pointer_scoped_field_wheel = true;
    root
}

/// The toast tone of an engine message's level.
fn tone(level: Level) -> Tone {
    match level {
        Level::Info => Tone::Info,
        Level::Success => Tone::Good,
        Level::Warning => Tone::Warn,
        Level::Error => Tone::Bad,
    }
}
