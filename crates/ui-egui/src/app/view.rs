use craft::behavior::{CanvasView, ZoomScheme};
use craft::ui::canvas::{NavigationOptions, ViewCommands, ViewRequest, WheelScheme};
use serde_json::Value;
use vectorcraft_doc::hit::drawn_object;
use vectorcraft_engine::Prefs;
use vectorcraft_engine::doc::CanvasKind;

use super::{VectorcraftApp, View, ViewInfo, panels};
use crate::state::ViewMove;

/// The canvas's navigation options for `p`: the wheel, Animated Zoom, the trackpad and touch gestures.
pub(crate) fn navigation(p: &Prefs) -> NavigationOptions {
    let mut options = NavigationOptions::default();
    options.wheel = if p.zoom_with_mouse_wheel { WheelScheme::Zoom } else { WheelScheme::Scroll };
    options.zoom_at_pointer_off_document = true;
    options.ctrl_wheel_sideways = p.ctrl_wheel_scrolls_sideways && !p.zoom_with_mouse_wheel;
    options.animated_zoom = crate::canvas::animated_zoom(p);
    options.eased_wheel_zoom = options.animated_zoom;
    options.scrubby_zoom = options.animated_zoom;
    options.trackpad_rotate = p.trackpad_rotate_view;
    options.touch_gestures = p.touch_gestures;
    options.overscroll = true;
    options.flick_panning = false;
    options.grabbing_hand = true;
    options
}

/// The zoom rungs and range of a document on `canvas` ([`crate::state::canvas_zoom_scheme`]), with
/// 100 % at the device zoom that shows a document inch in `print` screen points
/// ([`crate::state::print_ppi`]; one document point per screen point when `None`) on a display of
/// `native_ppp` pixels per point.
pub(crate) fn zoom_scheme(print: Option<f64>, native_ppp: f32, canvas: CanvasKind, large: bool) -> ZoomScheme {
    crate::state::canvas_zoom_scheme_for(canvas, large).with_hundred(crate::state::zoom_baseline(print) * f64::from(native_ppp))
}

/// Whether view command `command` fits the view to the window (`Some(true)`), sets a zoom
/// percentage (`Some(false)`), or leaves the zoom alone (`None`).
pub(crate) fn fits_window(command: ViewCommands) -> Option<bool> {
    match command {
        ViewCommands::FitOnScreen | ViewCommands::FillScreen | ViewCommands::FitArtboard | ViewCommands::FitLayers => Some(true),
        ViewCommands::RotateClockwise | ViewCommands::RotateCounterclockwise | ViewCommands::ResetRotation => None,
        _ => Some(false),
    }
}

/// Fits `cv` to show all art and artboards in window `win`:
/// - Uses the full document bounds (`art_bounds` union artboards) whenever they fit inside the
///   viewport at `scheme`'s minimum zoom (so off-area art that can fit in the window, e.g. at
///   `x = 9,000`, is included).
/// - Otherwise uses the artboards and the art ([`vectorcraft_doc::Document::on_canvas_art_bounds`])
///   that meet the drawing area, each in full, so that an artboard or art far away (e.g.
///   `x = 1,400,000`) does not leave the view on blank pasteboard. With nothing on the drawing area,
///   the first artboard is shown.
pub(crate) fn fit_all_in_window(app: &mut VectorcraftApp, win: crate::doc_windows::Win, cv: &mut CanvasView, ppp: f32, scheme: &ZoomScheme) -> bool {
    let margin = craft_geom::Vec2::new(30.0, 30.0);
    let full_rect = app.session.documents().get(win.0).and_then(|st| {
        let boards = st.doc.artboards.iter().map(|a| a.rect).reduce(|r, a| r.union(a));
        craft_geom::union_opt(st.doc.art_bounds(), boards)
    });
    let infinite = app.session.documents().get(win.0).is_some_and(|st| st.doc.canvas.is_infinite());
    if let Some(full) = full_rect {
        let mut trial = *cv;
        craft::behavior::canvas::zoom::fit_rect(&mut trial, full, full.size(), ppp, margin, scheme);
        if infinite {
            *cv = trial;
            return true;
        }
        let screen = trial.rect.expand(1.0);
        let corners = [
            craft_geom::Point::new(full.x0, full.y0),
            craft_geom::Point::new(full.x1, full.y0),
            craft_geom::Point::new(full.x1, full.y1),
            craft_geom::Point::new(full.x0, full.y1),
        ];
        if corners.iter().all(|&p| screen.contains(trial.to_screen(p))) {
            *cv = trial;
            return true;
        }
    }
    let bounded = app.session.documents().get(win.0).and_then(|st| {
        craft_geom::union_opt(st.doc.on_canvas_art_bounds(), st.doc.on_canvas_artboard_bounds()).or_else(|| st.doc.artboards.first().map(|a| a.rect))
    });
    if let Some(rect) = bounded {
        craft::behavior::canvas::zoom::fit_rect(cv, rect, rect.size(), ppp, margin, scheme);
        return true;
    }
    false
}

impl VectorcraftApp {
    /// Keep `views` aligned with the session's documents (a new one starts at its saved view, and
    /// opens in a floating window while Open Documents As Tabs is cleared). The views Window › New
    /// Window opened go with their documents.
    ///
    /// A view stays with its document when documents change order or close (`document.move`,
    /// `file.close`, also several of them in one recording or batch, #5663): the views are matched
    /// to the documents by the uid each was synced with, a closed document's view is dropped and a
    /// new document gets its saved view.
    pub fn sync_views(&mut self) {
        panels::gradient::settle_ended_location_scrub(self);
        let docs = self.session.documents();
        let documents_changed = docs.iter().map(|d| d.uid).ne(self.view_uids.iter().copied());
        if documents_changed && self.view_uids.len() == self.views.len() {
            let mut old: Vec<Option<View>> = std::mem::take(&mut self.views).into_iter().map(Some).collect();
            self.views = docs
                .iter()
                .map(|d| {
                    self.view_uids.iter().position(|u| *u == d.uid).and_then(|k| old.get_mut(k)).and_then(Option::take).unwrap_or_else(|| View::of(d))
                })
                .collect();
        }
        self.views.truncate(docs.len());
        self.views.extend(docs.iter().skip(self.views.len()).map(View::of));
        // A new view counts its zoom from the main window's display, where it is first shown.
        let main = self.main_ppi();
        for (view, doc) in self.views.iter_mut().zip(docs) {
            view.artboard = view.artboard.min(doc.doc.artboards.len().saturating_sub(1));
            view.shown_ppi.get_or_insert(main);
        }
        let changed_uids = documents_changed.then(|| docs.iter().map(|d| d.uid).collect::<Vec<_>>());
        let uids = changed_uids.as_deref().unwrap_or(&self.view_uids);
        if documents_changed {
            self.ui.image_trace_panel.retain_open_drawings(uids);
            self.ui.svg_source_editor.retain_documents(docs);
        }
        // Each source holds a box for every object of its drawing.
        self.canvas.content_bounds.retain(|((uid, _), _)| uids.contains(uid));
        self.canvas.content_bounds_sources.retain(|uid, _| uids.contains(uid));
        let closed: Vec<u64> = self.view_uids.iter().filter(|u| !uids.contains(u)).copied().collect();
        self.closed_memory.closed(&closed);
        for &uid in &closed {
            self.ui.stroke_panel.forget_document(uid);
            self.ui.popup_views.forget_document(uid);
        }
        if let Some(ctx) = &self.ui_ctx {
            for uid in closed {
                panels::layers::forget(ctx, uid);
            }
            panels::layers::retain_open(ctx, uids);
            panels::history::retain_bookmark_thumbnails(ctx, docs);
        }
        if let Some(uids) = changed_uids {
            self.view_uids = uids;
        }
        crate::doc_windows::retain_views(self);
        crate::doc_windows::opened(self);
        // Undo can remove the Artboard tool's active or additionally selected boards. Repair only
        // invalid indices: valid multiselection, drag state and tool options must survive history.
        if self.session.tool_id() != "artboard" || self.session.tool_busy() {
            return;
        }
        let Some(n) = self.session.active().map(|d| d.doc.artboards.len()).filter(|n| *n > 0) else { return };
        let Some(view) = self.session.active_index().and_then(|i| self.views.get_mut(i)) else { return };
        let options = self.session.tool_options();
        let Some(selected) = options["selected"].as_array() else { return };
        let mut valid: Vec<usize> = selected.iter().filter_map(Value::as_u64).filter_map(|i| usize::try_from(i).ok()).filter(|i| *i < n).collect();
        if valid.len() != selected.len() {
            if valid.is_empty() {
                valid.push(view.artboard);
            }
            if let Some(active) = valid.first() {
                view.artboard = *active;
            }
            self.session.set_tool_option("selected", &serde_json::json!(valid));
        }
    }

    /// The active document's uid, how many times the tool has started afresh
    /// ([`vectorcraft_engine::Session::tool_resets`]) and the artboards the Artboard tool has
    /// selected (null with another tool), which [`Self::follow_artboard_tool`] compares before and
    /// after a command.
    pub(super) fn artboard_tool_state(&self) -> (Option<u64>, u64, Value) {
        let selected = if self.session.tool_id() == "artboard" { self.session.tool_options()["selected"].clone() } else { Value::Null };
        (self.session.active().map(|d| d.uid), self.session.tool_resets(), selected)
    }

    /// After a command run with the Artboard tool, given [`Self::artboard_tool_state`] from before
    /// it: when the command chose another document, or started the tool afresh in the same one
    /// (File › Revert, a `command.batch` or `action.batch` that reverts it or switches to another
    /// document and back), the tool takes the document's active artboard, as choosing its tab
    /// does. When the command changed the artboards the tool has selected (Paste and Cut with the
    /// tool, `tool.setOption`), also after starting it afresh (a batch step after the revert or the
    /// switch), the tool's active artboard becomes the active one (the view's), as a click with the
    /// tool makes it.
    pub(super) fn follow_artboard_tool(&mut self, before: (Option<u64>, u64, Value)) {
        self.sync_views();
        if self.session.tool_id() != "artboard" {
            return;
        }
        let Some(n) = self.session.active().map(|d| d.doc.artboards.len()).filter(|n| *n > 0) else { return };
        let (doc, resets, selected) = self.artboard_tool_state();
        // The tool started afresh during the command, and no later step (a Paste or Cut) set its options.
        let reset = resets != before.1;
        let fresh = reset && !self.session.tool_set_since_reset();
        if fresh || (doc != before.0 && !reset) {
            panels::artboards::select(self, panels::artboards::selected(self, n));
        } else if (reset || selected != before.2)
            && let Some(i) = self.session.tool_options()["active"].as_u64().and_then(|i| usize::try_from(i).ok())
            && i < n
            && let Some(v) = self.view_mut()
        {
            v.artboard = i;
        }
    }

    pub fn view(&self) -> Option<&View> {
        self.session.active_index().and_then(|i| self.views.get(i))
    }

    /// Whether the active document is in Outline view (View › Outline); false without one.
    pub fn outline_view(&self) -> bool {
        self.view().is_some_and(|v| v.outline)
    }

    /// The zero point shown by rulers and position fields: the document's with global rulers, the
    /// active artboard's with artboard rulers. Command coordinates stay absolute.
    pub(crate) fn ruler_origin(&self) -> craft_geom::Point {
        let artboard = self.view().map_or(0, |v| v.artboard);
        self.session.active().map_or(craft_geom::Point::ZERO, |d| d.doc.ruler_origin_for(artboard))
    }

    /// The screen points an inch takes at 100% zoom with Display Print Size at 100% Zoom on, for
    /// the current window's display; `None` with it off ([`crate::state::print_ppi`]).
    pub(crate) fn print_ppi(&self) -> Option<f64> {
        self.print_ppi_of(crate::doc_windows::current(self))
    }

    /// The canvas of window `w`'s document, or of the active document without `w`; standard when
    /// there is none.
    pub(crate) fn canvas_of(&self, w: Option<crate::doc_windows::Win>) -> CanvasKind {
        let index = w.map(|w| w.0).or_else(|| crate::doc_windows::current(self).map(|w| w.0));
        index.and_then(|i| self.session.documents().get(i)).map_or(CanvasKind::Standard, |st| st.doc.canvas)
    }

    /// [`Self::print_ppi`] for window `w`: the density its view's zoom counts from, which is the
    /// density of the display that shows it once [`Self::settle_screen_ppi`] has run.
    pub(crate) fn print_ppi_of(&self, w: Option<crate::doc_windows::Win>) -> Option<f64> {
        let counted = w.and_then(|w| crate::doc_windows::view(self, w)?.shown_ppi);
        let ppi = counted.unwrap_or_else(|| w.map_or(self.main_ppi(), |w| self.window_ppi(w)));
        crate::state::print_ppi(self.session.prefs.display_print_size, ppi.ppi())
    }

    /// The density of the display that shows window `w`: its own OS window's when it floats in one
    /// that the host found on a display, else the main window's ([`Self::main_ppi`]).
    fn window_ppi(&self, w: crate::doc_windows::Win) -> crate::ScreenPpi {
        crate::doc_windows::screen_ppi(self, w).unwrap_or(self.main_ppi())
    }

    /// The density the main window's views count from: the host's reading, or while the main
    /// window's display has not answered, the last reading, so every view there counts from the
    /// same density.
    fn main_ppi(&self) -> crate::ScreenPpi {
        match self.services.screen_ppi {
            crate::ScreenPpi::Unread => self.canvas.windows.main_read.unwrap_or(crate::ScreenPpi::Unread),
            read => read,
        }
    }

    /// Takes `ppi` as the density the host read for the main window's display, `None` for a
    /// display that reports no size ([`crate::Services::screen_ppi`]), and settles the views
    /// ([`Self::settle_screen_ppi`]). Returns whether the density changed.
    pub fn set_screen_ppi(&mut self, ppi: Option<f64>) -> bool {
        self.set_screen_reading(crate::ScreenPpi::Read(ppi))
    }

    /// [`Self::set_screen_ppi`] with the host's reading, [`crate::ScreenPpi::Unread`] while the
    /// main window's display is unknown or has not answered.
    pub fn set_screen_reading(&mut self, ppi: crate::ScreenPpi) -> bool {
        if self.services.screen_ppi == ppi {
            return false;
        }
        // A switch of the preference made since the last frame applies before the reading does.
        self.follow_print_size_switch();
        self.services.screen_ppi = ppi;
        if ppi != crate::ScreenPpi::Unread && self.session.prefs.display_print_size {
            self.canvas.windows.main_read = Some(ppi);
        }
        self.settle_screen_ppi();
        true
    }

    /// Gives each window's view the density of the display that shows it. With Display Print Size
    /// at 100% Zoom on, a view moved between two displays the host has read keeps its zoom
    /// percentage (a display that reports no size counts 96 points to an inch), so the art keeps
    /// its physical size on the new display; the views of other displays keep their zoom. At the
    /// first reading of a view's display, a view that still has the zoom a fit or the document's
    /// saved view gave it keeps that zoom, and any other view keeps its percentage, counted from
    /// 96 points to an inch until then.
    pub(crate) fn settle_screen_ppi(&mut self) {
        for w in crate::doc_windows::windows(self) {
            self.settle_window_ppi(w, true);
        }
    }

    /// [`Self::settle_screen_ppi`] for window `w` alone. With `keep` false (a fit made for the
    /// window), the view counts from the display's reading, without a change of zoom; while the
    /// display is being read, it counts from the last reading, and the reading still to come
    /// leaves its zoom alone.
    pub(crate) fn settle_window_ppi(&mut self, w: crate::doc_windows::Win, keep: bool) {
        let on = self.session.prefs.display_print_size;
        let now = self.window_ppi(w);
        let is_large = self.session.documents().get(w.0).is_some_and(|d| d.doc.is_large_canvas());
        let reading = crate::doc_windows::screen_ppi(self, w).unwrap_or(self.services.screen_ppi);
        let canvas = self.canvas_of(Some(w));
        let Some(v) = crate::doc_windows::view_mut(self, w) else { return };
        // Off, a view counts from no reading, so the first one after the preference is turned on
        // keeps the zoom chosen meanwhile.
        if !on {
            v.shown_ppi = Some(crate::ScreenPpi::Unread);
            v.fit_unread = false;
            return;
        }
        if !keep {
            // While the display is being read, the fit counts from the last reading, as the other
            // views there do, and the reading keeps its zoom. A floating window whose display has
            // not answered keeps counting from the density it was last shown at.
            match now {
                crate::ScreenPpi::Unread => {
                    v.shown_ppi.get_or_insert(now);
                }
                read => v.shown_ppi = Some(read),
            }
            v.fit_unread = reading == crate::ScreenPpi::Unread;
            return;
        }
        // A fit made while its display is being read waits for that reading.
        if v.fit_unread && reading == crate::ScreenPpi::Unread {
            return;
        }
        // A display that has not answered yet leaves the view counting from the last one read, so
        // the answer, when it comes, keeps the zoom percentage.
        let crate::ScreenPpi::Read(after) = now else {
            v.shown_ppi.get_or_insert(now);
            return;
        };
        let fitted = v.fit_zoom.is_some_and(|zoom| v.has_zoom(zoom));
        let before = match v.shown_ppi {
            _ if fitted && v.fit_unread => None,
            Some(crate::ScreenPpi::Read(before)) => Some(before),
            _ if fitted => None,
            _ => Some(None),
        };
        v.fit_unread = false;
        if let Some(before) = before
            && before != after
            && let (Some(b), Some(a)) = (crate::state::print_ppi(on, before), crate::state::print_ppi(on, after))
        {
            v.zoom = canvas.clamp_zoom_for(v.zoom * a / b, is_large);
        }
        v.shown_ppi = Some(now);
    }

    /// [`Self::settle_screen_ppi`] when the main window's density or a floating window's changed
    /// since it last ran from here, or a window started or stopped floating, or Presentation Mode
    /// started or ended. With Display Print Size at 100% Zoom off, the desktop host does not read
    /// the displays: every density read before is forgotten, so the readings after the preference
    /// is turned on again count as first readings.
    pub(crate) fn settle_screen_ppi_if_changed(&mut self) {
        self.follow_print_size_switch();
        let key = (self.services.screen_ppi, crate::doc_windows::floating_ppi(self));
        if self.canvas.windows.settled.as_ref() != Some(&key) {
            self.settle_screen_ppi();
            self.canvas.windows.settled = Some(key);
        }
    }

    /// Takes in a change of Display Print Size at 100% Zoom since this last ran: turned off, every
    /// density read before is forgotten; turned on, every view's zoom counts as the one its first
    /// reading keeps.
    fn follow_print_size_switch(&mut self) {
        let off = !self.session.prefs.display_print_size;
        let was_off = std::mem::replace(&mut self.canvas.windows.print_size_off, off);
        if off && !was_off {
            crate::doc_windows::forget_ppi(self);
            self.services.screen_ppi = crate::ScreenPpi::Unread;
            self.canvas.windows.main_read = None;
            self.services.screens.clear();
            for w in crate::doc_windows::windows(self) {
                if let Some(v) = crate::doc_windows::view_mut(self, w) {
                    v.shown_ppi = Some(crate::ScreenPpi::Unread);
                }
            }
        }
        if was_off && !off {
            // The zoom chosen while it was off stays when the displays are read.
            for w in crate::doc_windows::windows(self) {
                if let Some(v) = crate::doc_windows::view_mut(self, w) {
                    v.fit_zoom = Some(v.zoom);
                }
            }
        }
    }

    pub fn view_mut(&mut self) -> Option<&mut View> {
        self.sync_views();
        let i = self.session.active_index()?;
        self.views.get_mut(i)
    }

    /// The active view as its canvas last showed it: none before the canvas has laid out with area,
    /// or without a document.
    pub fn canvas_view(&self) -> Option<CanvasView> {
        let v = self.view()?;
        (v.rect.width() > 0.0 && v.rect.height() > 0.0).then(|| v.canvas(self.ui_scaling(), v.rect))
    }

    /// Preferences › User Interface › UI Scaling, as the interface applies it.
    pub(crate) fn ui_scaling(&self) -> f32 {
        super::applied_ui_scaling(self.session.prefs.ui_scaling)
    }

    /// Ask the active view's canvas to run `request` in its next pass; `bounds` are the layers' bounds
    /// for Fit Layers.
    pub(crate) fn request_view(&mut self, request: ViewRequest, bounds: Option<craft_geom::Rect>) {
        if let Some(v) = self.view_mut() {
            v.request = Some((request, bounds));
        }
    }

    /// The active view was moved by a command since `before`: its canvas eases from `before`.
    pub(crate) fn ease_view(&mut self, before: View) {
        let scaling = self.ui_scaling();
        if let Some(v) = self.view_mut() {
            v.moved = Some(ViewMove::Ease(before.canvas(scaling, v.rect)));
        }
    }

    /// Runs `command` on the active view at once, in the canvas its last pass laid out, and eases the canvas there;
    /// `bounds` are the layers' bounds for Fit Layers. Without a window, or before the canvas was laid out, the canvas
    /// runs it in its next pass.
    pub(crate) fn view_now(&mut self, command: ViewCommands, bounds: Option<craft_geom::Rect>) {
        let (Some(ctx), Some(win), Some(_)) = (self.ui_ctx.clone(), crate::doc_windows::current(self), self.canvas_view()) else {
            return self.request_view(ViewRequest::Command(command), bounds);
        };
        let (scaling, ppp) = (self.ui_scaling(), ctx.pixels_per_point());
        self.before_view_command(win, command);
        let canvas = self.canvas_of(Some(win));
        let large = !canvas.is_infinite() && self.session.documents().get(win.0).is_some_and(|st| st.doc.is_large_canvas());
        let scheme = zoom_scheme(self.print_ppi_of(Some(win)), ppp / ctx.zoom_factor(), canvas, large);
        if command == ViewCommands::FitOnScreen {
            let Some(before) = self.view().copied() else { return };
            let mut cv = before.canvas(scaling, before.rect);
            if fit_all_in_window(self, win, &mut cv, ppp, &scheme) {
                if let Some(v) = self.view_mut() {
                    v.set_canvas(&cv, scaling);
                }
                self.after_view_command(win, command);
                self.ease_view(before);
            }
            return;
        }
        let target = crate::canvas::view_target(self, win, &scheme);
        let Some(v) = self.view_mut() else { return };
        let before = *v;
        let mut cv = v.canvas(scaling, v.rect);
        let layers = move || bounds;
        if command.apply(&mut cv, &target, Some(&layers), ppp, &scheme) {
            v.set_canvas(&cv, scaling);
            self.after_view_command(win, command);
            self.ease_view(before);
        }
    }

    /// Before view command `command` runs on window `w`'s view: a fit to the window is made for the
    /// display the window is on now, and a zoom percentage (Actual Size) counts from the density the
    /// view counts from, which a reading still to come rescales (Display Print Size at 100% Zoom).
    pub(crate) fn before_view_command(&mut self, w: crate::doc_windows::Win, command: ViewCommands) {
        if let Some(fit) = fits_window(command) {
            self.settle_window_ppi(w, !fit);
        }
    }

    /// After view command `command` ran on window `w`'s view: a fit to the window is kept at the
    /// first reading of its display; a zoom percentage keeps its percentage then.
    pub(crate) fn after_view_command(&mut self, w: crate::doc_windows::Win, command: ViewCommands) {
        if let Some(fit) = fits_window(command)
            && let Some(v) = crate::doc_windows::view_mut(self, w)
        {
            v.fit_zoom = fit.then_some(v.zoom);
        }
    }

    /// [`Self::view_info`] with the zoom and the screen of `view`, the canvas's view in a pass whose zoom or pan the
    /// active view does not have yet.
    pub(crate) fn view_info_on(&self, view: &CanvasView) -> ViewInfo {
        ViewInfo {
            zoom: view.zoom,
            screen: Some(self.screen_frame_of(view)),
            ruler_ticks: crate::canvas::rulers::video_ticks(self, view.zoom),
            ..self.view_info()
        }
    }

    pub fn view_info(&self) -> ViewInfo {
        // The tools measure their tolerances and widgets in the interface's points.
        let zoom = self.view().map_or(1.0, |v| v.zoom / f64::from(self.ui_scaling()));
        ViewInfo {
            zoom,
            outline: self.outline_view(),
            show_artboards: self.ui.view.artboards,
            smart_guides: self.ui.view.smart_guides,
            guides: self.ui.view.guides_shown(),
            hide_templates: !self.ui.view.templates,
            snap_to_grid: self.ui.view.snap_to_grid,
            pixel_preview: self.ui.view.pixel_preview,
            snap_to_pixel: self.ui.view.snap_to_pixel,
            // View › Hide Edges: the canvas draws neither the bounding box (with the type widget)
            // nor the Live Corners widgets, and the tools do not answer the pointer on them.
            show_bbox: self.ui.view.bounding_box && self.ui.view.edges,
            snap_to_point: self.ui.view.snap_to_point,
            snap_to_glyph: self.ui.view.snap_to_glyph,
            corner_widgets: self.ui.view.corner_widgets && self.ui.view.edges,
            edges: self.ui.view.edges,
            shape_widgets: self.ui.view.shape_widgets,
            screen: self.screen_frame(),
            artboard: self.view().map_or(0, |v| v.artboard),
            ruler_ticks: crate::canvas::rulers::video_ticks(self, zoom),
            // The handle side the canvas draws the bounding box's handles from, so that a press takes the whole drawn
            // handle.
            theme_handle_side: self.canvas.theme_handle_side.map_or(vectorcraft_tools::DEFAULT_THEME_HANDLE_SIDE, f64::from),
        }
    }

    /// Whether the drawing tools show precise cursors: General › Use Precise Cursors is on, or Caps Lock is
    /// (`Session::caps_lock`, which the canvas keeps at the host's state and `view.capsLock` sets). The canvas's pointer
    /// follows it.
    pub(crate) fn precise_cursors(&self) -> bool {
        self.session.prefs.use_precise_cursors || self.session.caps_lock
    }

    /// Takes the host's Caps Lock state `on` when it changes: the session follows it until the next change, and a
    /// `view.capsLock` call between changes stays in place.
    pub(crate) fn follow_caps_lock(&mut self, on: bool) {
        if self.canvas.host_caps_lock == Some(on) {
            return;
        }
        let first_reading = self.canvas.host_caps_lock.is_none();
        self.canvas.host_caps_lock = Some(on);
        // A `view.capsLock` call that set the state before the first reading stays in place, whichever value it set;
        // that reading is only the baseline.
        if first_reading && self.session.caps_lock_set {
            return;
        }
        // During an interaction the command runs for the same value too: a preview may have set it, and Cancel
        // would then put back the state from before the preview over the host's.
        if (self.session.caps_lock != on || self.session.in_interaction())
            && let Err(err) = self.run("view.capsLock", serde_json::json!({ "on": on }))
        {
            log::error!("Could not update the Caps Lock state: {err}");
        }
    }
}

impl VectorcraftApp {
    /// The selection's bounding box, rotated with rotated objects unless Keep Bounding Box Square to
    /// the Page is on, around what the canvas shows ([`Session::shown_box`]); with
    /// anchors selected with Direct Selection, the box around them and any whole objects, square to the page, which
    /// `object.setBounds` then edits (#1824). The canvas and the Rotate field read it every
    /// frame: it is measured once per revision.
    pub fn selection_box(&mut self) -> Option<vectorcraft_doc::OrientedBox> {
        let st = self.session.active()?;
        let measure = self.session.bounds_measure();
        let measured_for = (st.uid, st.revision, measure, measure.preview.then(vectorcraft_render::effects::stroke::trim_key));
        let key = (measured_for, self.session.prefs.bounding_box_stays_square);
        if let Some((k, b)) = self.canvas.selection_box
            && k == key
        {
            return b;
        }
        let b = match vectorcraft_effects::preview::drawn_anchor_bounds_with(&st.selection, &st.doc, measure) {
            Some(r) => Some(vectorcraft_doc::OrientedBox::aligned(r)),
            None => self.session.shown_box(&st.selection.objects),
        };
        self.canvas.selection_box = Some((key, b));
        b
    }

    /// The key object that Transform Each can measure a drag of the selection by
    /// ([`vectorcraft_doc::hit::transform_each_key`]), with its bounding box, whether or not the switch is on.
    /// The Control bar and the canvas read it every frame: it is measured once per revision.
    pub(crate) fn key_object_box(&mut self) -> Option<(vectorcraft_doc::NodeId, vectorcraft_doc::OrientedBox)> {
        let st = self.session.active()?;
        st.selection.key?;
        let measure = self.session.bounds_measure();
        let measured_for = (st.uid, st.revision, measure, measure.preview.then(vectorcraft_render::effects::stroke::trim_key));
        let key = (measured_for, self.session.prefs.bounding_box_stays_square);
        if let Some((k, b)) = self.canvas.key_object_box
            && k == key
        {
            return b;
        }
        let b = vectorcraft_doc::hit::transform_each_key(&st.doc, &st.selection).and_then(|id| Some((id, self.session.shown_box(&[id])?)));
        self.canvas.key_object_box = Some((key, b));
        b
    }

    /// The object that a Transform Each control makes the key object when it is turned on while the selection has no key:
    /// the one Align to Key Object takes ([`panels::align::topmost_key`]), when Transform Each can measure by it
    /// ([`vectorcraft_doc::hit::can_transform_each_by`]). The Control bar reads it every frame: it is found once per
    /// revision.
    pub(crate) fn transform_each_pick(&mut self) -> Option<vectorcraft_doc::NodeId> {
        let st = self.session.active()?;
        if st.selection.has_key() || st.selection.objects.len() < 2 {
            return None;
        }
        let key = (st.uid, st.revision);
        if let Some((k, pick)) = self.canvas.transform_each_pick
            && k == key
        {
            return pick;
        }
        let pick = panels::align::topmost_key(self).filter(|id| vectorcraft_doc::hit::can_transform_each_by(&st.doc, &st.selection, *id));
        self.canvas.transform_each_pick = Some((key, pick));
        pick
    }

    /// The angle the selected objects keep after a rotation, which the Rotate fields show and set: that
    /// of [`Self::selection_box`], also while Keep Bounding Box Square to the Page draws the box square
    /// to the page.
    pub(crate) fn selection_angle(&mut self) -> f64 {
        if !self.session.prefs.bounding_box_stays_square {
            return self.selection_box().map_or(0.0, |b| b.angle);
        }
        let Some(st) = self.session.active() else { return 0.0 };
        let key = (st.uid, st.revision);
        if let Some((k, angle)) = self.canvas.selection_angle
            && k == key
        {
            return angle;
        }
        let shown = vectorcraft_doc::hit::drawn_document(&st.doc, st.selection.objects.iter().copied());
        let angle = st.selection.box_angle(&shown);
        self.canvas.selection_angle = Some((key, angle));
        angle
    }

    /// The selection's page-aligned box for X, Y, W and H and the Info panel. Its reference
    /// points are used unless the symbol registration point is active.
    pub fn selection_page_box(&mut self) -> Option<vectorcraft_doc::OrientedBox> {
        self.selection_page_readout().map(|measured| vectorcraft_doc::OrientedBox::aligned(measured.rect))
    }

    /// The panel readout is measured once per document revision and measurement preference.
    pub(crate) fn selection_page_readout(&mut self) -> Option<vectorcraft_effects::preview::PageBoundsReadout> {
        let st = self.session.active()?;
        let measure = self.session.bounds_measure();
        let key = (st.uid, st.revision, measure, measure.preview.then(vectorcraft_render::effects::stroke::trim_key));
        if let Some((k, measured)) = self.canvas.selection_page_bounds
            && k == key
        {
            return measured;
        }
        let measured = self.session.selection_page_readout();
        self.canvas.selection_page_bounds = Some((key, measured));
        measured
    }

    /// The selection's visual bounds (strokes included, effects left out) where the canvas shows it,
    /// square to the page: measured once per revision, as the canvas reads it every frame (a traced
    /// photo selects a group of hundreds of thousands of paths).
    pub fn selection_bounds(&mut self) -> Option<craft_geom::Rect> {
        self.selection_bounds_of(self.session.active_index()?)
    }

    /// [`Self::selection_bounds`] for the document at `index`. The canvas keeps the last one measured; a pane of a
    /// document that is not current brings its own ([`crate::canvas::marks::PaneMemos`]).
    pub(crate) fn selection_bounds_of(&mut self, index: usize) -> Option<craft_geom::Rect> {
        let st = self.session.documents().get(index)?;
        let key = (st.uid, st.revision);
        if let Some((k, b)) = self.canvas.selection_bounds
            && k == key
        {
            return b;
        }
        let symbols = st.doc.symbol_boxes();
        let shown = st.selection.objects.iter().filter_map(|id| drawn_object(&st.doc, *id));
        let b = shown.fold(None, |acc, n| craft_geom::union_opt(acc, n.visual_bounds_with(&symbols)));
        self.canvas.selection_bounds = Some((key, b));
        b
    }

    /// The art and the artboards together, the span of the canvas's scroll bars.
    pub fn content_bounds(&mut self) -> Option<craft_geom::Rect> {
        let index = self.session.active_index()?;
        self.content_bounds_of(index)
    }

    /// The art and the artboards together of the document at `index`, the size each of its windows' canvases fits
    /// and scrolls in. Selection changes keep the drawing snapshot, so they keep its measurements too.
    pub(crate) fn content_bounds_of(&mut self, index: usize) -> Option<craft_geom::Rect> {
        let docs = self.session.documents();
        let st = docs.get(index)?;
        let key = (st.uid, st.revision);
        let fonts = vectorcraft_text::shared_layout_inputs();
        let art = std::sync::Arc::as_ptr(&st.doc);
        // Only reuse measurements this cache made. A caller can clear or replace the public entries.
        if let Some(source) = self.canvas.content_bounds_sources.get_mut(&st.uid)
            && source.doc.as_ptr() == art
            && source.fonts == fonts
            && let Some((previous, rect)) =
                self.canvas.content_bounds.iter_mut().find(|(previous, rect)| *previous == (st.uid, source.revision) && *rect == source.rect)
        {
            *previous = key;
            source.revision = st.revision;
            return *rect;
        }
        #[cfg(test)]
        CONTENT_MEASURES.with(|n| n.set(n.get() + 1));
        let boards = st.doc.artboards.iter().map(|a| a.rect).reduce(|r, a| r.union(a));
        // The objects that this version of the drawing shares with the one measured last keep their boxes.
        let mut kept = self.canvas.content_bounds_sources.remove(&st.uid).map(|source| source.kept).unwrap_or_default();
        let b = craft_geom::union_opt(kept.measure(&st.doc, fonts), boards);
        // An older snapshot of this drawing and the drawings that have closed leave the cache.
        self.canvas.content_bounds.retain(|((uid, _), _)| *uid != st.uid && docs.iter().any(|d| d.uid == *uid));
        self.canvas.content_bounds.push((key, b));
        self.canvas.content_bounds_sources.retain(|uid, _| docs.iter().any(|d| d.uid == *uid));
        let source = crate::caches::ContentBoundsSource { doc: std::sync::Arc::downgrade(&st.doc), fonts, revision: st.revision, rect: b, kept };
        self.canvas.content_bounds_sources.insert(st.uid, source);
        b
    }
}

#[cfg(test)]
thread_local! {
    /// How many times this thread measured a document's content bounds ([`VectorcraftApp::content_bounds_of`]).
    pub(crate) static CONTENT_MEASURES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animated_wheel_zoom_is_enabled_when_the_wheel_usually_scrolls() {
        let mut prefs = Prefs { gpu_performance: true, animated_zoom: true, zoom_with_mouse_wheel: false, ..Default::default() };
        assert!(navigation(&prefs).eased_wheel_zoom);
        prefs.animated_zoom = false;
        assert!(!navigation(&prefs).eased_wheel_zoom);
    }
}
