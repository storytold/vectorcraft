//! What the document canvas takes by drop: panel payloads (swatches, appearances, styles, symbols, brushes, library
//! items) and artwork carried out of a document's canvas by a Selection move, in the source's own window or another
//! tab, pane or window. A library text goes into the type under the pointer, where a caret shows its place, or else is
//! placed as an object of its own. The drag session resolves a drop in the pass after the release; `show` applies it.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use craft::behavior::{CanvasView, Cursor, CursorIcon, CursorPriority, DropOperation, Input, Metrics, Sense};
use craft::ui::canvas::{ToolContext, ToolPointer};
use craft::ui::contract::{
    Common, Component, Cx, DragPreview, DropMark, DropTarget, ListDrag, MeasureCx, OsFiles, Pointer as _, Props, Role, Show as _,
};
use craft::ui::style::{ComponentStyle, StyleCx};
use craft_geom::Point;
use egui::{Pos2, Rect, Response, Ui, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::cmd::library::ItemKind;
use vectorcraft_tools::drawn::objects_on_canvas;
use vectorcraft_tools::text::TypePlace;

use super::BodyKind;
use super::outline::{hit_at, hit_with};
use crate::VectorcraftApp;
use crate::doc_windows::Win;
use crate::panel_drag::{PanelDrag, run_with_pattern};
use crate::panels::brushes::BrushKey;
use crate::panels::brushes::BrushLibraries;
use crate::panels::graphic_styles::StyleDrag;
use crate::panels::library_panel::{self, LibraryKey, LibraryKind as _};
use crate::panels::symbols::{SymbolKey, SymbolLibraries};
use crate::place::{CanvasDrop, CanvasFiles};

/// Artwork a Selection move carries out of its canvas: the objects the move started with (an Alt-copy's preview copies
/// are not carried), the press point they were grabbed at, and the source's revision when the carry began, so an edited
/// source carries nothing. A switch to another document gives the move up, which puts back the document the move started
/// from: the art is still carried while the source has that document's content.
#[derive(Clone, Debug)]
pub(crate) struct CarriedArt {
    /// The source document's uid.
    pub(crate) document: u64,
    /// The objects that travel.
    pub(crate) ids: Vec<NodeId>,
    /// The document point the objects were grabbed at.
    pub(crate) grab: Point,
    /// `DocState::revision` of the source when the carry began.
    pub(crate) revision: u64,
    /// The source's document before the move began.
    pub(crate) before: Arc<vectorcraft_doc::Document>,
}

/// What a drop carries to `apply_drop`.
#[derive(Clone, Debug)]
enum Payload {
    Panel(PanelDrag),
    Style(StyleDrag),
    Symbol(SymbolKey),
    Brush(BrushKey),
    Library(LibraryKey),
    Art(CarriedArt),
}

/// A drop released on the canvas: its payload, the document point it landed at, the canvas zoom there (for hit
/// tolerance) and the operation the held modifiers pick (Alt copies, adds a style on top).
#[derive(Clone, Debug)]
pub(crate) struct Dropped {
    payload: Payload,
    at: Point,
    zoom: f64,
    op: DropOperation,
}

/// The style of the drop catcher: it paints nothing.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
#[non_exhaustive]
pub struct CanvasDropsStyle {
    #[style(metrics)]
    metrics: Metrics,
}

/// A drop target for one payload type `P`: `make` turns the payload into the canvas's own, or refuses it. `seen` is
/// the operation of the last payload it accepted at the pointer. Where `covered` (another window lies over the canvas),
/// it takes nothing: that window's targets take the drop. `mark` shows where the payload goes: the whole canvas, unless
/// [`Target::marked`] gives another.
struct Target<'a, F> {
    view: &'a CanvasView,
    covered: &'a dyn Fn(Pos2) -> bool,
    make: F,
    mark: DropMark,
    seen: Cell<Option<DropOperation>>,
}

impl<'a, F> Target<'a, F> {
    fn new(rect: Rect, view: &'a CanvasView, covered: &'a dyn Fn(Pos2) -> bool, make: F) -> Self {
        Target { view, covered, make, mark: DropMark::Into(rect), seen: Cell::new(None) }
    }

    fn marked(self, mark: DropMark) -> Self {
        Target { mark, ..self }
    }
}

impl<P: ?Sized, F: Fn(&P) -> Option<Payload>> DropTarget<P> for Target<'_, F> {
    type Drop = Dropped;

    fn accept(&self, payload: &P, at: Pos2, op: DropOperation) -> Option<Dropped> {
        if (self.covered)(at) {
            return None;
        }
        let payload = (self.make)(payload)?;
        self.seen.set(Some(op));
        Some(Dropped { payload, at: self.view.to_doc(at), zoom: self.view.zoom, op })
    }

    fn mark(&self, _: &Dropped) -> DropMark {
        self.mark
    }
}

/// The catcher of every drop the canvas takes. A pane (`BodyKind::Pane`) takes carried artwork and
/// OS file drops for its document.
#[derive(Component, Props)]
#[component(canvas_control)]
pub(crate) struct CanvasDrops<'a> {
    #[common]
    common: Common,
    view: CanvasView,
    kind: BodyKind,
    /// The uid of the document the canvas shows.
    document: u64,
    /// The revert count of the document the canvas shows: an appearance, graphic style or brush dragged from contents
    /// File › Revert replaced is refused.
    reverts: u64,
    /// `(uid, reverts)` of every open document: a symbol dragged from contents File › Revert replaced is refused.
    contents: Vec<(u64, u64)>,
    /// `(uid, revision)` of every open document: carried art whose source is not listed unchanged is refused.
    sources: Vec<(u64, u64)>,
    /// Whether the art being carried is taken though its source's revision moved: its move was given up, or a pane finds
    /// it still previewed, and the source has the content the move started from ([`CarriedArt::before`]), and the
    /// document a tab rest showed is still the current one.
    given_up: bool,
    /// The move that carried the art shifts only its patterns now ([`crate::caches::CanvasCache::moves_patterns`]): the
    /// art is refused, and the shift goes on in its own document.
    moves_patterns: bool,
    /// The preference Alt-Drag Keeps the Copy When Alt Is Released First.
    keeps_copies: bool,
    /// The art being carried has shown a copy which that preference keeps ([`crate::caches::CanvasCache::kept_copy`]).
    kept_copy: &'a Cell<bool>,
    /// Whether another window lies over the canvas at a point of it: a floating panel's OS window, or another
    /// document's.
    covered: &'a dyn Fn(Pos2) -> bool,
    /// The cursor of the art held over the pane, set in a pass the pane would take it.
    cursor: &'a Cell<Option<CursorIcon>>,
    /// The library text held over the canvas goes into the type under it, where a caret shows its place instead of a
    /// mark round the canvas.
    into_type: bool,
    /// Whether that caret shows, set in a pass the canvas would take the text.
    caret: &'a Cell<bool>,
    out: &'a RefCell<Option<Dropped>>,
    /// The files from the OS the canvas places, and where their drop goes.
    files: (CanvasFiles<'a>, &'a RefCell<Option<CanvasDrop>>),
    /// Whether this viewport owns any active OS file hover/drop and may register its `OsFiles` target.
    accept_os_files: bool,
}

impl Component for CanvasDrops<'_> {
    const ROLE: Role = Role::None;
    const PARTS: bool = false;
    const STOPS: bool = false;
    const INPUT: Input = Input::Display;
    const SHOWS_LABEL: bool = false;
    const OVERLAYS: bool = false;
    type Style = CanvasDropsStyle;
    type Output = Response;

    fn style(_: &StyleCx<'_>, _: CanvasDropsStyleKey) -> CanvasDropsStyle {
        CanvasDropsStyle { metrics: Metrics::new() }
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> Vec2 {
        Vec2::ZERO
    }

    fn sense(&self) -> Sense {
        Sense::empty()
    }

    fn update(&mut self, cx: &mut Cx<'_, Self>) {
        let rect = cx.rect;
        let (sources, given_up, view, covered) = (&self.sources, self.given_up, &self.view, self.covered);
        let taken = |a: &CarriedArt| !self.moves_patterns && (given_up || sources.contains(&(a.document, a.revision)));
        let art = Target::new(rect, view, covered, |a: &CarriedArt| taken(a).then(|| Payload::Art(a.clone())));
        let mut dropped = cx.drop_target::<CarriedArt, _>(&art);
        if let (Some(op), Some((carried, _))) = (art.seen.get(), cx.dragging::<CarriedArt>()) {
            // Into another view of its document the art moves, unless Alt copies it or the copy is kept; another document
            // takes a copy.
            let here = carried.document == self.document;
            if here && self.keeps_copies && op == DropOperation::Copy {
                self.kept_copy.set(true);
            }
            let kept = here && self.kept_copy.get();
            if self.kind == BodyKind::Pane || kept {
                let icon = if here && op != DropOperation::Copy && !kept { CursorIcon::Move } else { CursorIcon::Copy };
                cx.cursor(icon, CursorPriority::Drag);
                self.cursor.set(Some(icon));
            }
        }
        if self.kind == BodyKind::Live {
            // The art of this canvas's own document is not accepted as a panel payload: its move resumes.
            let panel = Target::new(rect, view, covered, |p: &PanelDrag| match p {
                PanelDrag::Art { .. } => None,
                PanelDrag::Appearance { .. } if p.appearance_for(self.document, self.reverts).is_none() => None,
                _ if p.stale_rows(Some((self.document, self.reverts))) => None,
                _ => Some(Payload::Panel(p.clone())),
            })
            .marked(if self.into_type { DropMark::None } else { DropMark::Into(rect) });
            let here = (self.document, self.reverts);
            let style = Target::new(rect, view, covered, |d: &StyleDrag| ((d.document, d.reverts) == here).then(|| Payload::Style(d.clone())));
            // A symbol of any open document's current contents.
            let symbol = Target::new(rect, view, covered, |d: &ListDrag<SymbolKey>| {
                self.contents.contains(&(d.grabbed.doc, d.grabbed.reverts)).then(|| Payload::Symbol(d.grabbed.clone()))
            });
            let brush = Target::new(rect, view, covered, |d: &ListDrag<BrushKey>| {
                ((d.grabbed.doc, d.grabbed.reverts) == here).then(|| Payload::Brush(d.grabbed.clone()))
            });
            let library = Target::new(rect, view, covered, |d: &ListDrag<LibraryKey>| Some(Payload::Library(d.grabbed.clone())));
            let panel_drop = cx.drop_target::<PanelDrag, _>(&panel);
            self.caret.set(self.into_type && panel.seen.get().is_some() && panel_drop.is_none());
            let style = cx.drop_target::<StyleDrag, _>(&style);
            let symbol = cx.drop_target::<ListDrag<SymbolKey>, _>(&symbol);
            let brush = cx.drop_target::<ListDrag<BrushKey>, _>(&brush);
            let library = cx.drop_target::<ListDrag<LibraryKey>, _>(&library);
            dropped = dropped.or(panel_drop).or(style).or(symbol).or(brush).or(library);
        }
        if self.accept_os_files {
            let (files, out) = &self.files;
            *out.borrow_mut() = cx.drop_target::<OsFiles, _>(files);
        }
        *self.out.borrow_mut() = dropped;
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

/// Shows the drop catcher over the body of window `win` and applies the drop released on it. While the tiled panes
/// draw before the current window's body ([`super::panes`]), the catcher of a pane in the main window waits for that
/// body, whose tool starts the carry it catches: the pane's area is noted instead. A pane in an OS window of its own
/// catches in that window, in its own points.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut Ui, win: Win, kind: BodyKind) {
    let rect = ui.max_rect();
    if kind == BodyKind::Pane
        && ui.ctx().viewport_id() == egui::ViewportId::ROOT
        && let Some(later) = &mut app.canvas.panes.drops
    {
        later.push((win, rect, ui.layer_id()));
        return;
    }
    #[cfg(test)]
    app.caught.fail("drops", win);
    let view = match kind {
        BodyKind::Live => app.canvas_view(),
        BodyKind::Pane => pane_view(app, win, rect),
    };
    let (Some(view), Some((document, reverts))) = (view, app.session.documents().get(win.0).map(|d| (d.uid, d.reverts))) else { return };
    let contents = app.session.documents().iter().map(|d| (d.uid, d.reverts)).collect();
    let sources = app.session.documents().iter().map(|d| (d.uid, d.revision)).collect();
    // A tab rest leaves the art to the document it showed while that is the current one: any canvas or pane takes it
    // then, and nothing once that document was closed or left by other means.
    let current = app.session.active().map(|d| d.uid);
    // A pane also takes art that came back to its canvas and left it again: the source still previews its move there.
    // That canvas itself does not, as the move goes on in it.
    let previews = |d: &vectorcraft_engine::DocState, a: &CarriedArt| {
        kind == BodyKind::Pane && d.interaction.as_ref().is_some_and(|it| Arc::ptr_eq(&it.doc, &a.before))
    };
    let given_up = craft::ui::runtime::drag::active::<CarriedArt>(ui.ctx()).is_some_and(|a| {
        app.canvas.carry_target.is_none_or(|target| Some(target) == current)
            && app.session.documents().iter().any(|d| d.uid == a.document && (d.same_content(&a.before) || previews(d, &a)))
    });
    let into_type = if kind == BodyKind::Live { held_text_place(app, ui.ctx(), &view, rect) } else { None };
    let caret = Cell::new(false);
    let (out, files_out, cursor) = (RefCell::new(None), RefCell::new(None), Cell::new(None));
    let kept_copy = Cell::new(app.canvas.kept_copy);
    let ctx = ui.ctx().clone();
    let accept_os_files = crate::place::os_drop_for_viewport(app, &ctx);
    let covered = |at: Pos2| crate::panel_docking::os_window_at(app, &ctx, at);
    let files = (CanvasFiles::new(app, rect, &view, (kind == BodyKind::Pane).then_some(document)), &files_out);
    let drops = CanvasDrops {
        common: Common::new(),
        view,
        kind,
        document,
        reverts,
        contents,
        sources,
        given_up,
        moves_patterns: app.canvas.moves_patterns,
        keeps_copies: app.session.prefs.alt_drag_keeps_copy,
        kept_copy: &kept_copy,
        covered: &covered,
        cursor: &cursor,
        into_type: into_type.is_some(),
        caret: &caret,
        out: &out,
        files,
        accept_os_files,
    };
    drops.id_salt(("canvas-drops", win)).show_at(ui, rect);
    if caret.get()
        && let Some(TypePlace { byte, caret: Some(line), .. }) = into_type
    {
        super::overlays::show_drop_caret(ui, rect, line, byte);
    }
    app.canvas.kept_copy = kept_copy.get();
    follow_carry_cursor(app, &ctx, cursor.get());
    if let Some(files) = files_out.take() {
        app.canvas.windows.os_drop_viewport = None;
        if kind == BodyKind::Pane {
            app.ui.home = None;
            crate::doc_windows::show_window(app, win);
        }
        crate::place::canvas_drop(app, ui.ctx(), files);
        if ui.ctx().viewport_id() != egui::ViewportId::ROOT {
            ui.ctx().send_viewport_cmd_to(ui.ctx().viewport_id(), egui::ViewportCommand::Focus);
        }
        ui.ctx().request_repaint();
    }
    let Some(drop) = out.take() else { return };
    match kind {
        BodyKind::Live => {
            if let Err(e) = apply_drop(app, &drop) {
                app.status(e);
            }
        }
        BodyKind::Pane => drop_on_pane(app, win, &drop),
    }
    // The keyboard follows the art out of a document's OS window; a floating window takes it as it comes to the front.
    #[cfg(not(target_arch = "wasm32"))]
    if ui.ctx().viewport_id() == egui::ViewportId::ROOT && crate::doc_windows::current(app) == Some(win) {
        crate::doc_windows::focus_main_window(app, ui.ctx());
    }
    ui.ctx().request_repaint();
}

/// Window `win`'s view over its pane's art area `rect`.
fn pane_view(app: &VectorcraftApp, win: Win, rect: Rect) -> Option<CanvasView> {
    crate::doc_windows::view(app, win).map(|v| v.canvas(app.ui_scaling(), rect))
}

/// Applies `drop`, released on window `win`'s pane, which becomes the current window first; when the drop fails, the
/// window that was current comes back and the status bar shows the error.
pub(crate) fn drop_on_pane(app: &mut VectorcraftApp, win: Win, drop: &Dropped) {
    let before = crate::doc_windows::current(app);
    app.ui.home = None;
    crate::doc_windows::show_window(app, win);
    let result = apply_drop(app, drop);
    if let (Err(_), Some(b)) = (&result, before) {
        crate::doc_windows::show_window(app, b);
    }
    if let Err(e) = result {
        app.status(e);
    }
}

/// Shows the cursor of the pane that would take the carried art in the other windows too: during the drag the OS shows
/// the cursor of the window the button was pressed in. `icon` is the one the running window's pane asked for.
fn follow_carry_cursor(app: &mut VectorcraftApp, ctx: &egui::Context, icon: Option<CursorIcon>) {
    let (here, frame) = (ctx.viewport_id(), ctx.cumulative_frame_nr_for(egui::ViewportId::ROOT));
    if let Some(icon) = icon {
        let before = app.canvas.carry_cursor.replace((here, frame, icon));
        if before.is_none_or(|(window, seen, shown)| (window, shown) != (here, icon) || seen + 1 < frame) {
            // The window with the button may have drawn before this one.
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    } else if let Some((window, seen, icon)) = app.canvas.carry_cursor
        && window != here
        && frame <= seen + 1
        && craft::ui::runtime::drag::active::<CarriedArt>(ctx).is_some()
    {
        craft::ui::runtime::cursor::request(ctx, Cursor::System(icon), CursorPriority::Drag);
    }
}

/// Starts carrying the art of a Selection, Direct Selection, Group Selection or Shared Points move that left the
/// canvas, handing it to the drag session. Moves of anchors or segments stay reshapes, and moves of patterns alone go
/// on where they are. `covered`: another window is
/// over the canvas at the pointer. → whether a carry runs.
pub(crate) fn carry_out(app: &mut VectorcraftApp, cx: &mut ToolContext<'_>, pointer: &ToolPointer, covered: bool) -> bool {
    let Some(reverts) = app.session.active().map(|st| st.reverts) else { return false };
    let Some(art) = carried(app, cx, pointer, covered) else { return false };
    // The drag session keeps the payload of the first exit, so a copy shown since then is noted beside it.
    let copies = |st: &vectorcraft_engine::DocState| {
        st.interaction.as_ref().and_then(|it| it.preview.as_ref()).is_some_and(|(_, params)| params["copy"] == json!(true))
    };
    app.canvas.kept_copy |= app.session.prefs.alt_drag_keeps_copy && app.session.active().is_some_and(copies);
    let panel = PanelDrag::Art { document: art.document, reverts, ids: art.ids.clone() };
    cx.start_drag_also(art, Arc::new(panel), DragPreview::None);
    true
}

/// The art a Selection, Direct Selection, Group Selection or Shared Points move carries with the pointer at
/// `pointer`, off the canvas or where another window (`covered`) is over it; `None` on the canvas or for any other gesture.
pub(crate) fn carried(app: &VectorcraftApp, cx: &ToolContext<'_>, pointer: &ToolPointer, covered: bool) -> Option<CarriedArt> {
    let tool = app.session.tool_id();
    let on_canvas = cx.rect.contains(pointer.pos) && !covered;
    if !vectorcraft_tools::catalog::is_selection_tool(tool) || on_canvas || app.canvas.moves_patterns {
        return None;
    }
    let st = app.session.active()?;
    let it = st.interaction.as_ref().filter(|i| i.label == "Move" || i.label == "Copy")?;
    if tool != "selection" && st.selection.objects.iter().any(|id| st.selection.partial(*id).is_some() || st.selection.segments.contains_key(id)) {
        return None;
    }
    // The art the drag started with: an Alt-copy's copies, selected while it previews, are not carried.
    let grab = app.canvas.grab?;
    Some(CarriedArt { document: st.uid, ids: it.selection.objects.clone(), grab, revision: st.revision, before: it.doc.clone() })
}

/// Runs the effect of `drop`, at the point it landed. Art of the canvas's own document resumes its move instead (a
/// drop in the source document moves, Alt or a kept copy copies); art of another document is copied and the source stays.
// PLAN: cv.S11 gives `apply_drop(app, drop, op)`; the operation is `drop.op`, the one `accept` received.
pub(crate) fn apply_drop(app: &mut VectorcraftApp, drop: &Dropped) -> Result<(), String> {
    let (at, zoom) = (drop.at, drop.zoom);
    let run = |app: &mut VectorcraftApp, id: &str, params: Value| app.run(id, params).map(drop_value).map_err(|e| e.to_string());
    let hit = || hit_at(app, at, zoom);
    match &drop.payload {
        Payload::Art(art) => {
            if app.session.active().is_some_and(|d| d.uid == art.document) {
                let (dx, dy) = (at.x - art.grab.x, at.y - art.grab.y);
                let mut params = json!({"ids": art.ids, "dx": dx, "dy": dy, "copy": drop.op == DropOperation::Copy || app.canvas.kept_copy});
                if let Some(st) = app.session.active() {
                    params = objects_on_canvas(&st.doc, art.ids.iter().copied(), params);
                }
                run(app, "object.move", params)
            } else {
                run(
                    app,
                    "edit.dropSelection",
                    json!({"sourceDocument": art.document, "ids": art.ids, "grab": [art.grab.x, art.grab.y], "at": [at.x, at.y]}),
                )
            }
        }
        // A symbol of contents File › Revert replaced places nothing.
        Payload::Symbol(key) if !app.session.documents().iter().any(|d| (d.uid, d.reverts) == (key.doc, key.reverts)) => Ok(()),
        Payload::Symbol(key) => run(app, "symbol.placeFromDocument", json!({"sourceDocument": key.doc, "name": key.name, "x": at.x, "y": at.y})),
        Payload::Library(key) if key.folder => Ok(()),
        Payload::Library(key) => match library_panel::parse(&key.panel) {
            Some((kind, library)) if kind.kind == SymbolLibraries::KIND => {
                run(app, "symbol.addFromLibrary", json!({"library": library, "name": key.name, "place": true, "x": at.x, "y": at.y}))
            }
            Some((kind, library)) if kind.kind == BrushLibraries::KIND => {
                let Some(hit) = hit() else { return Ok(()) };
                let owner = owner(app, &hit)?;
                run(app, "brush.addFromLibrary", json!({"library": library, "name": key.name, "apply": true, "ids": [owner]}))
            }
            _ => Ok(()),
        },
        Payload::Panel(PanelDrag::LibraryGraphic { library, item }) => {
            run(app, "library.use", json!({"library": library, "kind": "graphic", "item": item, "center": [at.x, at.y]}))
        }
        Payload::Panel(PanelDrag::LibraryItem { library, kind: ItemKind::Text, item }) => {
            // Typing in progress is an undo step of its own; the place is one in the text it leaves.
            crate::panels::character::end_typing(app);
            let mut params = json!({"library": library, "kind": "text", "item": item});
            match type_place(app, at) {
                Some(place) => {
                    params["place"] = json!("inline");
                    params["id"] = json!(place.id.0);
                    params["start"] = json!(place.byte);
                }
                None => params["center"] = json!([at.x, at.y]),
            }
            run(app, "library.use", params)
        }
        Payload::Brush(key) if app.session.active().is_some_and(|st| (st.uid, st.reverts) == (key.doc, key.reverts)) => match hit() {
            None if brush_has_art(app, key) && no_art_at(app, at, zoom) => {
                run(app, "brush.placeArt", json!({"name": key.name, "x": at.x, "y": at.y}))
            }
            None => Ok(()),
            Some(hit) => {
                let owner = owner(app, &hit)?;
                run(app, "brush.apply", json!({"name": key.name, "ids": [owner]}))
            }
        },
        Payload::Brush(_) => Ok(()),
        Payload::Style(style) if app.session.active().is_some_and(|st| (st.uid, st.reverts) == (style.document, style.reverts)) => {
            let Some(hit) = hit() else { return Ok(()) };
            let top = top_object(app, &hit)?;
            run(app, "graphicStyle.apply", json!({"name": style.name, "ids": [top], "add": drop.op == DropOperation::Copy}))
        }
        Payload::Style(_) => Ok(()),
        // Swatch rows of contents File › Revert replaced apply and place nothing.
        Payload::Panel(drag @ PanelDrag::Paint { .. }) if drag.stale_rows(app.session.active().map(|st| (st.uid, st.reverts))) => Ok(()),
        // A lone pattern swatch from the Swatches panel dropped where there is no art: a copy of its tile art with its tile.
        // Another document's pattern is added with it.
        Payload::Panel(drag @ PanelDrag::Paint { paint: vectorcraft_color::Paint::Pattern { pattern, .. }, rows: Some(rows), .. })
            if rows.names.len() == 1 && hit().is_none() && no_art_at(app, at, zoom) =>
        {
            let place = |app: &mut VectorcraftApp, name: &str| run(app, "pattern.placeArt", json!({"name": name, "x": at.x, "y": at.y}));
            match drag.pattern_to_bring(app.session.active().map(|st| st.uid)) {
                Some(dragged) => run_with_pattern(app, &dragged, |app, name, _| place(app, name)),
                None => place(app, pattern),
            }
        }
        // Swatch rows from the Swatches panel dropped where there is no art stamp
        // a 20x10mm rectangle per row (see below): more than one row stamps a row
        // of them. A lone row takes the single path after the pattern arm instead.
        Payload::Panel(PanelDrag::Paint { rows: Some(rows), .. }) if rows.names.len() > 1 && hit().is_none() && no_art_at(app, at, zoom) => {
            place_swatch_rects(app, rows, at)
        }
        // One swatch row from the Swatches panel dropped where there is no art: a
        // 20x10mm rectangle of it (a lone pattern swatch is placed by the arm above).
        Payload::Panel(PanelDrag::Paint { paint, rows: Some(rows), .. })
            if rows.names.len() == 1 && !matches!(paint, vectorcraft_color::Paint::Pattern { .. }) && hit().is_none() && no_art_at(app, at, zoom) =>
        {
            place_swatch_rects(app, rows, at)
        }
        Payload::Panel(drag @ PanelDrag::Paint { params, paint, rows, .. }) if !params.is_null() => {
            let destination = app.session.active().map(|st| st.uid);
            if rows.as_ref().is_some_and(|rows| !rows.unlinked_process_color && destination.is_some_and(|uid| uid != rows.document))
                && paint.color().is_some()
                && !paint.is_registration()
            {
                return Err(tl!("A linked color swatch can only be applied in its own document.").into());
            }
            if paint.color().is_some()
                && crate::panels::proxy_cmd(app, false) == "paint.setFill"
                && let Some((id, points)) = selected_mesh_drop(app, at, zoom)
                && let Some(st) = app.session.active()
                && let Some(paint) = drag.paint_in(st.uid)
            {
                let paint = if rows.as_ref().is_some_and(|r| r.document == st.uid) {
                    match params.get("swatch").and_then(Value::as_str) {
                        Some(name) => match st.doc.swatch_link(name) {
                            Some((base, tint)) => st.doc.tint_paint(&base, tint).or_else(|| st.doc.swatch(name).map(|w| w.paint.clone())),
                            None => st.doc.swatch(name).map(|w| w.paint.clone()),
                        }
                        .ok_or_else(|| tl!("The swatch no longer exists.").to_string())?,
                        None => paint,
                    }
                } else {
                    paint
                };
                let mut params = json!({"id": id.0, "points": points});
                vectorcraft_tools::params::add_point_paint(&mut params, &st.doc, &paint);
                return run(app, "object.mesh.setPointColor", params);
            }
            let Some(hit) = hit() else { return Ok(()) };
            if let Some(dragged) = drag.pattern_to_bring(destination) {
                let (owner, cmd) = (owner(app, &hit)?, crate::panels::proxy_cmd(app, false));
                return run_with_pattern(app, &dragged, |app, _, swatch| run(app, cmd, json!({"swatch": swatch, "ids": [owner], "focus": false})));
            }
            let Some(mut params) = drag.paint_drop_params(app.session.active().map(|st| (st.uid, st.reverts))) else { return Ok(()) };
            params["ids"] = json!([owner(app, &hit)?]);
            params["focus"] = json!(false);
            let cmd = crate::panels::proxy_cmd(app, false);
            if let Some(gradient) = params.get_mut("gradient").and_then(Value::as_object_mut) {
                if cmd == "paint.setStroke" {
                    gradient.remove("dither");
                }
                params["keepModel"] = json!(true);
            }
            run(app, cmd, params)
        }
        Payload::Panel(drag @ PanelDrag::Appearance { .. }) => {
            let Some(source) = app.session.active().and_then(|st| drag.appearance_for(st.uid, st.reverts)) else { return Ok(()) };
            let Some(hit) = hit() else { return Ok(()) };
            let target = top_object(app, &hit)?;
            if target == source.0 {
                return Ok(());
            }
            run(app, "appearance.copyFrom", json!({"source": source.0, "ids": [target]}))
        }
        Payload::Panel(_) => Ok(()),
    }
}

/// A swatch stamp: 20x10mm in document points.
const SWATCH_STAMP_W: f64 = 20.0 * 72.0 / 25.4;
/// A swatch stamp: 20x10mm in document points.
const SWATCH_STAMP_H: f64 = 10.0 * 72.0 / 25.4;

/// Stamps a 20x10mm rectangle per swatch row that still names a paint, edge to
/// edge in `rows` order and centred on `at`, each filled with its row's paint
/// and no stroke, all selected in one "Place Swatch Art" undo step. Rows of
/// this document keep their swatch link (global swatches keep updating them;
/// plain swatches apply flat, as on art) and rows of another document that is
/// still open are flattened to the shown color. Rows that name no paint
/// (groups, deleted swatches, another document's patterns) place nothing, as
/// does a drop with no rows left.
fn place_swatch_rects(app: &mut VectorcraftApp, rows: &crate::panel_drag::SwatchRows, at: Point) -> Result<(), String> {
    let run = |app: &mut VectorcraftApp, id: &str, params: Value| app.run(id, params).map(drop_value).map_err(|e| e.to_string());
    // Each row resolved live: this document's swatch, or the other document's
    // when the drag started there and File › Revert has not replaced it.
    let fills: Vec<Value> = {
        let Some(st) = app.session.active() else { return Ok(()) };
        let home = st.uid == rows.document;
        rows.names
            .iter()
            .filter_map(|name| {
                let doc = if home {
                    &st.doc
                } else {
                    app.session.documents().iter().find(|d| d.uid == rows.document && d.reverts == rows.reverts).map(|d| &d.doc)?
                };
                let w = doc.swatch(name)?;
                if w.paint.is_none() {
                    return None;
                }
                if home || name.as_str() == vectorcraft_color::swatch::REGISTRATION {
                    return Some(json!({"swatch": name}));
                }
                let spot = w.tint_of().and_then(|(base, _)| doc.swatch(base)).map_or(w.spot, |b| b.spot);
                let paint = match &w.paint {
                    vectorcraft_color::Paint::Solid { color, swatch: None, .. } if spot => {
                        vectorcraft_color::Paint::solid(doc.linked_color(*color, true))
                    }
                    p => p.clone(),
                };
                match &paint {
                    vectorcraft_color::Paint::Solid { .. } | vectorcraft_color::Paint::Gradient(_) => {
                        let mut v = crate::panel_drag::unlinked_params(&paint).unwrap_or_else(|| crate::panels::paint_params(&paint));
                        v["keepModel"] = json!(true);
                        Some(v)
                    }
                    _ => None,
                }
            })
            .collect()
    };
    if fills.is_empty() {
        return Ok(());
    }
    let Some(scope) = app.session.begin_named_undo_scope(Some("Place Swatch Art".into())) else {
        return Ok(());
    };
    let result: Result<(), String> = (|| {
        let (w, h, n) = (SWATCH_STAMP_W, SWATCH_STAMP_H, fills.len() as f64);
        let mut ids: Vec<u64> = Vec::new();
        for (i, mut fill) in fills.into_iter().enumerate() {
            let id = app
                .run(
                    "shape.rectangle",
                    json!({"x": at.x - n * w / 2.0 + i as f64 * w, "y": at.y - h / 2.0, "width": w, "height": h, "align": false, "select": false}),
                )
                .map_err(|e| e.to_string())?["id"]
                .as_u64()
                .ok_or_else(|| "shape.rectangle returned no id".to_string())?;
            // Clear any inherited appearance and transparency flags (e.g. extra fills/strokes, effects,
            // opacity, isolate/knockout when New Art Has Basic Appearance is off) so the stamp always has
            // a single plain fill and no stroke.
            run(app, "appearance.clear", json!({"ids": [id]}))?;
            run(app, "transparency.set", json!({"ids": [id], "isolate": false, "knockout": false, "knockoutShape": false}))?;
            fill["ids"] = json!([id]);
            fill["focus"] = json!(false);
            fill["objectOnly"] = json!(true);
            run(app, "paint.setFill", fill)?;
            run(app, "paint.setStroke", json!({"ids": [id], "none": true, "focus": false, "objectOnly": true}))?;
            ids.push(id);
        }
        run(app, "select.set", json!({"ids": ids}))
    })();
    app.session.end_undo_scope(scope, result.is_err());
    result
}

/// A command's result is no use to a drop.
fn drop_value(_: Value) {}

/// Where a library text dropped at document point `at` goes into the type there, as a click of the Type tool puts the
/// caret; `None` where it is placed as an object of its own. The drop does not ask about fonts that aren't available, as
/// that click does: the type keeps the fonts it names, as Place Inline leaves them.
fn type_place(app: &mut VectorcraftApp, at: Point) -> Option<TypePlace> {
    let view = app.view_info();
    let mut places = std::mem::take(&mut app.canvas.type_places);
    let place = app.session.with_tool_context(view, |cx| places.at(cx, at));
    app.canvas.type_places = places;
    place
}

/// [`type_place`] of the library text that a drag holds over the canvas shown in `rect` through `view`. With no such
/// text the layouts kept for it go.
fn held_text_place(app: &mut VectorcraftApp, ctx: &egui::Context, view: &CanvasView, rect: Rect) -> Option<TypePlace> {
    let held = craft::ui::runtime::drag::dragging::<PanelDrag>(ctx);
    let Some((_, at)) = held.filter(|(drag, at)| matches!(**drag, PanelDrag::LibraryItem { kind: ItemKind::Text, .. }) && rect.contains(*at)) else {
        app.canvas.type_places = Default::default();
        return None;
    };
    type_place(app, view.to_doc(at))
}

/// The id a paint or brush lands on: the path hit, a compound path as a whole.
fn owner(app: &VectorcraftApp, hit: &vectorcraft_doc::hit::Hit) -> Result<u64, String> {
    let st = app.session.active().ok_or("no document")?;
    Ok(vectorcraft_tools::xform::paint_owner(&st.doc, hit.leaf).0)
}

/// The topmost object a hit belongs to, in the current isolation.
fn top_object(app: &VectorcraftApp, hit: &vectorcraft_doc::hit::Hit) -> Result<u64, String> {
    let st = app.session.active().ok_or("no document")?;
    Ok(hit.top_object(st.isolation).0)
}

/// Whether the brush `key` names has art to place: a scatter, art or pattern brush of its source document.
fn brush_has_art(app: &VectorcraftApp, key: &BrushKey) -> bool {
    app.session
        .documents()
        .iter()
        .find(|d| d.uid == key.doc)
        .and_then(|d| vectorcraft_brush::find(&d.doc, &key.name))
        .and_then(|b| serde_json::to_value(b).ok()) // PLAN: assumed `Brush: Serialize` with a "type" tag, as the panel's `def`
        .is_some_and(|v| matches!(v["type"].as_str(), Some("scatter" | "art" | "pattern")))
}

/// Whether no art is under document point `p` at `zoom`, with fills counted even with Object Selection by Path Only and
/// type objects by their area even with Type Object Selection by Path Only: a brush's or a pattern swatch's art is
/// placed only there.
fn no_art_at(app: &VectorcraftApp, p: Point, zoom: f64) -> bool {
    hit_with(app, p, zoom, |doc, p, opt| {
        vectorcraft_doc::hit::hit_test(doc, p, vectorcraft_doc::hit::HitOptions { path_only: false, type_path_only: false, ..opt })
    })
    .is_none()
}

/// The selected, editable gradient mesh and its points that a solid color dropped at document
/// point `p` at `zoom` recolors: the topmost object within 5 screen pixels of `p` must be that mesh
/// (fills count even with Object Selection by Path Only, and clipping applies), or `p` lies on the
/// grid that the mesh's own effects draw it away from
/// ([`vectorcraft_tools::meshedit::moved_grid_at`]), and the points are its point within 5 screen
/// pixels, else the four points around its patch under `p`.
fn selected_mesh_drop(app: &VectorcraftApp, p: Point, zoom: f64) -> Option<(NodeId, Vec<usize>)> {
    let tol = 5.0 / zoom.max(1e-9);
    let st = app.session.active()?;
    let leaf = hit_with(app, p, zoom, |doc, p, opt| {
        let opt = vectorcraft_doc::hit::HitOptions { path_only: false, tol: opt.tol.max(tol), ..opt };
        let hit = vectorcraft_doc::hit::hit_test(doc, p, opt).map(|h| h.leaf);
        vectorcraft_tools::meshedit::moved_grid_at(doc, &st.selection, p, opt, hit, vectorcraft_tools::meshedit::is_gradient_mesh).or(hit)
    })?;
    if !st.selection.contains(leaf) || !st.doc.editable()(leaf) {
        return None;
    }
    Some((leaf, vectorcraft_tools::meshedit::color_points(&st.doc, leaf, p, tol)?))
}

#[cfg(test)]
mod tests;
