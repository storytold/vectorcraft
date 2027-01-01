//! Retype's scan mode on the canvas
//! (<https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html>).
//! Find Matching Fonts opens it: a dashed border shows around the words `type.retypeScan` found in the selection, one
//! border around words side by side in one font, and the panel lists the fonts of the largest. A click on another
//! word, or `retype.pick {at}`, tints every word in its font and lists its fonts; a drag draws a marquee, and
//! `retype.pick {area}` gives one, whose shapes are searched by themselves. The arrow keys pick the next border and the
//! one before it. The canvas takes no other press meanwhile.
//! Exit in the panel, Escape and `retype.exitScan` end the mode and leave the list, showing its favorite fonts alone
//! when it has some. The mode also ends when the document, its content or its selection changes and when another tool
//! is chosen; the Hand, Zoom and Rotate View tools work until the next tool is chosen, and a tool whose key is held
//! down until the key is let go. `retype.scan` says what the mode shows.

use std::sync::Arc;

use craft::behavior::{CancelReason, Cursor, CursorIcon};
use craft::ui::canvas::{CanvasTool, ToolAccess, ToolAction, ToolAnchor, ToolClaims, ToolContext, ToolKey, ToolPath, ToolPointer};
use craft::ui::contract::{Politeness, announce};
use craft::ui::primitives::{Draw, PaintShape, StrokeWidth};
use craft::ui::style::DataColor;
use craft_geom::{Point, Rect};
use egui::{Color32, Pos2};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_engine::DocState;
use vectorcraft_tools::xform::BLUE;

use super::{Found, MAX};
use crate::VectorcraftApp;

/// The tools that move the view alone, which leave the mode on while they are chosen.
const VIEW_TOOLS: [&str; 3] = ["hand", "zoom", "rotateView"];
/// The opacity of the tint over the words picked, of 255.
const TINT: u8 = 48;
/// The most borders described to assistive technology in each pass; the arrow keys reach all of them.
const ACCESS_BORDERS: usize = 64;
const NOT_SCANNING: &str = "Retype is not in scan mode: run Find Matching Fonts first";

/// The words in one font.
struct Group {
    /// The borders, the largest first, in document points.
    areas: Vec<Rect>,
    shapes: u64,
    /// Those shapes, by the numbers the scan gave them.
    members: Vec<usize>,
    fonts: Vec<Found>,
}

/// What the panel lists fonts for.
#[derive(Clone, Copy, PartialEq)]
enum Picked {
    /// The search found no word.
    Nothing,
    /// The words of a group, picked in one of its areas.
    Words {
        group: usize,
        area: usize,
    },
    Marquee(Rect),
}

/// The mode while it is on.
struct On {
    /// The document ([`vectorcraft_engine::DocState::uid`]), its content and the selection the words are for.
    doc: u64,
    content: Arc<Document>,
    selection: Vec<NodeId>,
    /// The tool the canvas runs the mode in place of: the one active when the mode began or chosen after a
    /// [`VIEW_TOOLS`] one, `None` while there is none ([`settled_tool`]).
    tool: Option<&'static str>,
    /// The `installed` param of the search, for a marquee's.
    installed: Value,
    /// The `script` param of the search, whose words the borders are around.
    script: Value,
    groups: Vec<Group>,
    /// Whether shapes of the whole selection were left out.
    truncated: bool,
    /// The installed fonts the search of the whole selection did not fully compare.
    skipped: u64,
    /// The selected images it did not read.
    not_read: Vec<u64>,
    picked: Picked,
}

impl On {
    /// The document, its content, its selection, and the layer objects enclosing that selection
    /// are as they were. A temporary tool or a view tool can be active.
    fn holds(&self, app: &VectorcraftApp) -> bool {
        let tool = app.session.tool_id();
        let same = |st: &DocState| st.uid == self.doc && st.selection.objects == self.selection && st.same_objects(&self.content, &self.selection);
        (self.tool.is_none_or(|own| own == tool) || VIEW_TOOLS.contains(&tool) || !app.held_tool.is_empty()) && app.session.active().is_some_and(same)
    }

    /// The group and the area of the smallest border around `at`.
    fn word_at(&self, at: Point) -> Option<(usize, usize)> {
        let areas = self.groups.iter().enumerate().flat_map(|(g, group)| group.areas.iter().enumerate().map(move |(a, area)| (g, a, area)));
        areas.filter(|(_, _, area)| area.contains(at)).min_by(|a, b| a.2.area().total_cmp(&b.2.area())).map(|(g, a, _)| (g, a))
    }

    fn picked_area(&self) -> Option<Rect> {
        match self.picked {
            Picked::Nothing => None,
            Picked::Words { group, area } => self.groups.get(group)?.areas.get(area).copied(),
            Picked::Marquee(area) => Some(area),
        }
    }

    /// Every border as its group and area, in the order the arrow keys go through them.
    fn borders(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.groups.iter().enumerate().flat_map(|(g, group)| (0..group.areas.len()).map(move |a| (g, a)))
    }

    /// The number of the border picked in [`Self::borders`].
    fn picked_border(&self) -> Option<usize> {
        let Picked::Words { group, area } = self.picked else { return None };
        self.borders().position(|border| border == (group, area))
    }

    /// Border `n` of `count` in words, with the best font of its group.
    fn border_text(&self, n: usize, count: usize, group: usize) -> String {
        let font = self.groups.get(group).and_then(|g| g.fonts.first());
        let font = font.map_or_else(|| tl!("No matching font").to_string(), |f| format!("{} {}", f.family, f.style));
        let (n, count) = ((n + 1).to_string(), count.to_string());
        crate::i18n::fmt(tl!("Word area {n} of {count}, {font}"), &[("n", &n), ("count", &count), ("font", &font)])
    }

    /// What is picked, in words.
    fn picked_text(&self) -> String {
        match self.picked {
            Picked::Nothing => tl!("No word picked").to_string(),
            Picked::Words { group, .. } => self.border_text(self.picked_border().unwrap_or(0), self.borders().count(), group),
            Picked::Marquee(_) => tl!("Marquee picked").to_string(),
        }
    }
}

/// What a gesture or a key on the canvas asks for, in document points.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Word(Point),
    Marquee(Rect),
    /// The border after the one picked, or the one before it.
    Next {
        forward: bool,
    },
}

/// The scan mode, and the gesture under way on the canvas.
#[derive(Default)]
pub(crate) struct Scan {
    on: Option<On>,
    /// Where the press went down, and where its drag is; in document points.
    from: Option<Point>,
    to: Option<Point>,
    /// The gestures that ended and the keys pressed in this pass, for [`run_on_canvas`] to act on.
    asked: Vec<Ask>,
    /// The marquee whose search runs.
    waiting: Option<Rect>,
    /// Leaving the mode set the panel's favorites filter, so the next search clears it.
    filtered: bool,
}

/// `area`'s corners on the screen, in order.
fn corners(cx: &ToolContext<'_>, area: Rect) -> Option<[Pos2; 4]> {
    let view = cx.space()?.view;
    Some([(area.x0, area.y0), (area.x1, area.y0), (area.x1, area.y1), (area.x0, area.y1)].map(|(x, y)| view.to_screen(Point::new(x, y))))
}

impl CanvasTool for Scan {
    fn press(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) -> ToolAction {
        let Some(space) = cx.space() else { return ToolAction::Ignored };
        self.from = Some(space.view.to_doc(pointer.pos));
        self.to = None;
        ToolAction::Claimed
    }

    fn drag(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        if self.from.is_some()
            && let Some(space) = cx.space()
        {
            self.to = Some(space.view.to_doc(pointer.pos));
        }
    }

    fn release(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        let (from, to) = (self.from.take(), self.to.take());
        let (Some(from), Some(space)) = (from, cx.space()) else { return };
        let marquee = to.map(|_| Rect::from_points(from, space.view.to_doc(pointer.pos))).filter(|r| r.width() > 0.0 && r.height() > 0.0);
        self.asked.push(marquee.map_or(Ask::Word(from), Ask::Marquee));
    }

    fn cancel(&mut self, _: CancelReason, _: &mut ToolContext<'_>) {
        (self.from, self.to) = (None, None);
    }

    fn claims(&self) -> ToolClaims {
        if self.on.as_ref().is_some_and(|on| on.borders().next().is_some()) { ToolClaims::NONE.nudges() } else { ToolClaims::NONE }
    }

    /// An arrow alone picks the next border (down, or toward the reading end) or the one before it.
    fn key(&mut self, key: &ToolKey, cx: &mut ToolContext<'_>) -> bool {
        let ToolKey::Nudge { direction, mods, .. } = key else { return false };
        if self.from.is_some() || !mods.is_none() {
            return false;
        }
        let along = if cx.direction().is_rtl() { -direction.x } else { direction.x };
        self.asked.push(Ask::Next { forward: along + direction.y > 0.0 });
        true
    }

    fn access(&self, _: &ToolContext<'_>) -> Option<ToolAccess> {
        let on = self.on.as_ref()?;
        let (count, picked) = (on.borders().count(), on.picked_border());
        let mut access = ToolAccess::new(tl!("Retype scan mode")).value(on.picked_text());
        if count > 0 {
            access = access.description(tl!("Press an arrow key to pick another word area."));
        }
        if let Some(area) = on.picked_area() {
            access = access.bounds(area);
        }
        for (n, (group, area)) in on.borders().enumerate().take(ACCESS_BORDERS) {
            let Some(area) = on.groups.get(group).and_then(|g| g.areas.get(area)) else { continue };
            let anchor = ToolAnchor::new(on.border_text(n, count, group), area.center());
            access = access.anchor(if picked == Some(n) { anchor.description(tl!("Picked")) } else { anchor });
        }
        Some(access)
    }

    fn paint(&self, draw: &Draw<'_>, cx: &ToolContext<'_>) {
        let Some(on) = &self.on else { return };
        let [r, g, b] = BLUE;
        let (line, tint) = (Color32::from_rgb(r, g, b), Color32::from_rgba_unmultiplied(r, g, b, TINT));
        for (at, group) in on.groups.iter().enumerate() {
            let picked = matches!(on.picked, Picked::Words { group, .. } if group == at);
            for area in &group.areas {
                let Some(points) = corners(cx, *area) else { continue };
                if picked {
                    draw.data_fill(&PaintShape::Polygon(points.to_vec()), DataColor::new(tint));
                }
                let [a, b, c, d] = points;
                draw.dashed(&[a, b, c, d, a], draw.dashes(), StrokeWidth::Thin, DataColor::new(line));
            }
        }
        let marquee = self.from.zip(self.to).map(|(a, b)| Rect::from_points(a, b)).or(self.waiting);
        if let Some(points) = marquee.or(on.picked_area()).and_then(|area| corners(cx, area)) {
            cx.marching_ants(&points, true);
        }
    }

    fn cursor(&self, _: &ToolContext<'_>) -> Cursor {
        Cursor::System(CursorIcon::Crosshair)
    }

    fn command_form(&self) -> ToolPath {
        ToolPath::Command("retype.pick")
    }
}

/// The active tool, unless it is there for the moment a key is held or moves the view alone.
fn settled_tool(app: &VectorcraftApp) -> Option<&'static str> {
    Some(app.session.tool_id()).filter(|tool| app.held_tool.is_empty() && !VIEW_TOOLS.contains(tool))
}

/// Is the scan mode on, for the document and the selection as they are?
pub(crate) fn scanning(app: &VectorcraftApp) -> bool {
    app.retype_scan.on.as_ref().is_some_and(|on| on.holds(app))
}

/// Does the canvas run the scan mode now, in place of the active tool?
pub(crate) fn runs_on_canvas(app: &VectorcraftApp) -> bool {
    app.ui.screen_mode != 3
        && app.ui.rearrange_placement.is_none()
        && app.retype_scan.on.as_ref().is_some_and(|on| on.tool == Some(app.session.tool_id()) && on.holds(app))
}

/// Runs `run` with the mode as the canvas tool while [`runs_on_canvas`], then does what its gestures ask for. Returns
/// whether it ran: the canvas runs the active tool only when it did not.
pub(crate) fn run_on_canvas(app: &mut VectorcraftApp, run: impl FnOnce(&mut VectorcraftApp, &mut Scan)) -> bool {
    if !runs_on_canvas(app) {
        return false;
    }
    if !crate::retype_runs::any_running(app) {
        app.retype_scan.waiting = None;
    }
    let mut scan = std::mem::take(&mut app.retype_scan);
    run(app, &mut scan);
    let asked = std::mem::take(&mut scan.asked);
    app.retype_scan = scan;
    for ask in asked {
        let done = match ask {
            Ask::Word(at) => pick_word(app, at),
            Ask::Marquee(area) => find_in_marquee(app, area),
            Ask::Next { forward } => pick_next(app, forward),
        };
        if let Err(e) = done {
            app.status(e);
        }
        if let Some(ctx) = &app.ui_ctx {
            ctx.request_repaint();
        }
    }
    true
}

/// Is a gesture of the mode under way on the canvas?
pub(crate) fn dragging(app: &VectorcraftApp) -> bool {
    app.retype_scan.from.is_some() && runs_on_canvas(app)
}

/// Ends the mode when what it is for changed. A [`VIEW_TOOLS`] tool chosen meanwhile leaves the mode without a tool,
/// and the next settled one is the one it takes the place of. A gesture ends when another tool gets the canvas.
pub(crate) fn sync(app: &mut VectorcraftApp) {
    if app.retype_scan.on.is_some() && !scanning(app) {
        end(app);
    }
    let settled = settled_tool(app);
    let held = !app.held_tool.is_empty();
    if let Some(on) = &mut app.retype_scan.on {
        // Under a held key the tool before it comes back.
        on.tool = if held { on.tool } else { settled };
    }
    if !runs_on_canvas(app) {
        (app.retype_scan.from, app.retype_scan.to) = (None, None);
    }
}

/// Ends the mode without a word. A marquee's search stops.
pub(super) fn end(app: &mut VectorcraftApp) {
    let filtered = app.retype_scan.filtered;
    app.retype_scan = Scan { filtered, ..Scan::default() };
    crate::retype_runs::drop_marquee_search(app);
}

/// Exit in the panel, Escape and `retype.exitScan`: ends the mode and says so. The panel then lists its favorite fonts
/// alone when it has some. False when the mode is off.
pub(crate) fn exit(app: &mut VectorcraftApp) -> bool {
    let on = scanning(app);
    end(app);
    if !on {
        return false;
    }
    // A new search of the selection still running does not open the mode again.
    crate::retype_runs::drop_panel_search(app);
    let favorite = app.ui.retype.fonts.iter().any(|f| app.ui.favorite_fonts.contains(&f.family));
    if favorite && !app.ui.retype.favorites_only {
        app.ui.retype.favorites_only = true;
        app.retype_scan.filtered = true;
    }
    let message = "Retype scan mode ended";
    if let Some(ctx) = &app.ui_ctx {
        announce(ctx, crate::i18n::msg(message), Politeness::Polite);
        ctx.request_repaint();
    }
    app.status(message);
    true
}

/// Escape: ends the mode, or during a drag on the canvas the drag alone. False when the mode is off.
pub(crate) fn escape(app: &mut VectorcraftApp) -> bool {
    let dragging = scanning(app) && app.retype_scan.from.is_some();
    if dragging {
        (app.retype_scan.from, app.retype_scan.to) = (None, None);
    }
    dragging || exit(app)
}

/// The favorites filter is the user's own from here on.
pub(super) fn filter_chosen(app: &mut VectorcraftApp) {
    app.retype_scan.filtered = false;
}

/// Clears the favorites filter that leaving the mode set, for a list that is a new one.
pub(super) fn clear_exit_filter(app: &mut VectorcraftApp) {
    if std::mem::take(&mut app.retype_scan.filtered) {
        app.ui.retype.favorites_only = false;
    }
}

/// `[x0, y0, x1, y1]` as `type.retypeScan` gives it.
fn rect(v: &Value) -> Option<Rect> {
    let n = |i: usize| v.get(i).and_then(Value::as_f64);
    Some(Rect::new(n(0)?, n(1)?, n(2)?, n(3)?))
}

/// The groups of `type.retypeScan`'s reply `r`.
fn groups(r: &Value) -> Vec<Group> {
    let group = |g: &Value| Group {
        areas: g["areas"].as_array().into_iter().flatten().filter_map(rect).collect(),
        shapes: g["shapes"].as_u64().unwrap_or(0),
        members: g["members"].as_array().into_iter().flatten().filter_map(|n| usize::try_from(n.as_u64()?).ok()).collect(),
        fonts: super::found(g),
    };
    r["groups"].as_array().into_iter().flatten().map(group).collect()
}

/// Shows what `type.retypeScan` with params `p` found, its reply `r`: the fonts of the words with the largest border, or
/// of the marquee with an `area`, and the mode, which a search of the whole selection opens.
pub(super) fn found(app: &mut VectorcraftApp, p: &Value, r: &Value) {
    let mut groups = groups(r);
    let truncated = r["truncated"].as_bool().unwrap_or(false);
    let skipped = r["installed"]["skipped"].as_u64().unwrap_or(0);
    let not_read: Vec<u64> = r["imagesNotRead"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
    let first = groups.first();
    let shapes = first.map_or_else(|| r["shapes"].as_u64().unwrap_or(0), |g| g.shapes);
    let fonts = first.map(|g| g.fonts.clone()).unwrap_or_default();
    clear_exit_filter(app);
    super::list_fonts(app, fonts, shapes, truncated, skipped, not_read.clone());
    app.retype_scan.waiting = None;
    let marquee = p.get("area").filter(|a| !a.is_null()).and_then(|_| {
        let mut group = groups.pop()?;
        Some((group.areas.pop()?, group.members))
    });
    if let Some((area, members)) = marquee {
        look_similar(app, &p["script"], Some(area), &members);
        if let Some(on) = &mut app.retype_scan.on {
            on.picked = Picked::Marquee(area);
        }
        announce_found(app);
        return;
    }
    look_similar(app, &p["script"], None, groups.first().map_or(&[], |g| &g.members));
    // A press made on the borders before these ones picks none of these.
    (app.retype_scan.from, app.retype_scan.to) = (None, None);
    let tool = settled_tool(app);
    app.retype_scan.on = app.session.active().map(|st| On {
        doc: st.uid,
        content: st.doc.clone(),
        selection: st.selection.objects.clone(),
        tool,
        installed: p.get("installed").cloned().unwrap_or(Value::Null),
        script: p["script"].clone(),
        picked: if groups.is_empty() { Picked::Nothing } else { Picked::Words { group: 0, area: 0 } },
        groups,
        truncated,
        skipped,
        not_read,
    });
    announce_found(app);
}

/// Looks for fonts like the shapes a search in `script` listed ([`super::similar::look`]). The
/// letter shapes similar fonts are found by are Latin, so a search for Japanese offers none.
fn look_similar(app: &mut VectorcraftApp, script: &Value, area: Option<Rect>, members: &[usize]) {
    if *script == super::script_name(super::Script::Japanese) {
        super::similar::reset(app);
    } else {
        super::similar::look(app, area, members);
    }
}

/// Tells assistive technology what is picked.
fn announce_pick(app: &VectorcraftApp) {
    if let (Some(ctx), Some(on)) = (&app.ui_ctx, &app.retype_scan.on) {
        announce(ctx, on.picked_text(), Politeness::Polite);
    }
}

/// Tells assistive technology what is picked and what the search of the fonts listed left out.
fn announce_found(app: &VectorcraftApp) {
    announce_pick(app);
    if let Some(ctx) = &app.ui_ctx {
        for line in super::left_out(&app.ui.retype) {
            announce(ctx, line, Politeness::Polite);
        }
    }
}

/// Picks the word whose border is around `at` ([`pick_border`]).
fn pick_word(app: &mut VectorcraftApp, at: Point) -> Result<(), String> {
    let on = app.retype_scan.on.as_ref().ok_or(NOT_SCANNING)?;
    let (group, area) = on.word_at(at).ok_or("No word with a border is there: drag a marquee around it")?;
    pick_border(app, group, area)
}

/// Picks the border after the one picked, or the one before it, going round; from none, the first or the last.
fn pick_next(app: &mut VectorcraftApp, forward: bool) -> Result<(), String> {
    let on = app.retype_scan.on.as_ref().ok_or(NOT_SCANNING)?;
    let borders: Vec<(usize, usize)> = on.borders().collect();
    let last = borders.len().saturating_sub(1);
    let next = match (on.picked_border(), forward) {
        (Some(at), true) if at < last => at + 1,
        (Some(at), false) if at > 0 => at - 1,
        (_, true) => 0,
        (_, false) => last,
    };
    let Some(&(group, area)) = borders.get(next) else { return Ok(()) };
    pick_border(app, group, area)
}

/// Picks area `area` of group `group`, tints every word in its font and lists its fonts.
fn pick_border(app: &mut VectorcraftApp, group: usize, area: usize) -> Result<(), String> {
    let on = app.retype_scan.on.as_mut().ok_or(NOT_SCANNING)?;
    // A word of the group listed keeps the list, and the similar fonts under it.
    let listed = matches!(on.picked, Picked::Words { group: was, .. } if was == group);
    let picked = Picked::Words { group, area };
    let changed = std::mem::replace(&mut on.picked, picked) != picked;
    let (truncated, skipped, not_read) = (on.truncated, on.skipped, on.not_read.clone());
    let script = on.script.clone();
    let words = on.groups.get(group).filter(|_| !listed).map(|g| (g.fonts.clone(), g.shapes, g.members.clone()));
    app.retype_scan.waiting = None;
    // A search still running, for a marquee or of the whole selection, does not replace the list.
    crate::retype_runs::drop_panel_search(app);
    let left_out = super::left_out(&app.ui.retype);
    if let Some((fonts, shapes, members)) = words {
        super::list_fonts(app, fonts, shapes, truncated, skipped, not_read);
        look_similar(app, &script, None, &members);
    }
    if super::left_out(&app.ui.retype) != left_out {
        // The list of a marquee's search gives way to one whose search left out something else.
        announce_found(app);
    } else if changed {
        announce_pick(app);
    }
    Ok(())
}

/// The params of a marquee's search, in the Script menu's script.
fn marquee_params(app: &VectorcraftApp, area: Value, installed: Value) -> Value {
    json!({ "count": MAX, "area": area, "installed": installed, "script": super::script_name(app.ui.retype.script) })
}

/// A marquee drawn on the canvas: its search runs as Find Matching Fonts' does, off the UI thread.
fn find_in_marquee(app: &mut VectorcraftApp, area: Rect) -> Result<(), String> {
    let installed = app.retype_scan.on.as_ref().map(|on| on.installed.clone()).ok_or(NOT_SCANNING)?;
    let p = marquee_params(app, json!([area.x0, area.y0, area.x1, area.y1]), installed);
    crate::retype_runs::start(app, "type.retypeScan", p, true)?;
    if crate::retype_runs::any_running(app) {
        app.retype_scan.waiting = Some(area);
    }
    Ok(())
}

/// `retype.scan`, `retype.pick` and `retype.exitScan`.
pub(super) fn command(app: &mut VectorcraftApp, id: &str, p: &Value) -> Result<Value, String> {
    sync(app);
    match id {
        "retype.scan" => return Ok(state(app)),
        "retype.pick" => pick(app, p)?,
        _ => {
            exit(app);
        }
    }
    Ok(super::list(app))
}

/// `retype.pick {at} | {area, installed?}`.
fn pick(app: &mut VectorcraftApp, p: &Value) -> Result<(), String> {
    let given = |key: &str| p.get(key).filter(|v| !v.is_null());
    let installed = crate::menus::opt_bool(p, "installed")?;
    match (given("at"), given("area")) {
        (Some(at), None) => {
            if installed.is_some() {
                return Err("`installed` goes with `area`".into());
            }
            let at = match at.as_array().map(Vec::as_slice) {
                Some([x, y]) => x.as_f64().zip(y.as_f64()),
                _ => None,
            };
            let (x, y) = at.ok_or("`at` must be [x, y]")?;
            pick_word(app, Point::new(x, y))
        }
        (None, Some(area)) => {
            if app.retype_scan.on.is_none() {
                return Err(NOT_SCANNING.into());
            }
            let p = marquee_params(app, area.clone(), json!(installed));
            super::search(app, &p)?;
            // A search running in the background does not replace this one's list; bad params leave it running.
            crate::retype_runs::drop_panel_search(app);
            Ok(())
        }
        _ => Err("retype.pick takes `at` or `area`".into()),
    }
}

/// What `retype.scan` returns.
fn state(app: &VectorcraftApp) -> Value {
    let corners = |r: &Rect| json!([r.x0, r.y0, r.x1, r.y1]);
    let on = app.retype_scan.on.as_ref();
    let groups: Vec<Value> = on
        .map(|on| {
            let group = |g: &Group| json!({ "areas": g.areas.iter().map(corners).collect::<Vec<_>>(), "shapes": g.shapes, "fonts": g.fonts.len() });
            on.groups.iter().map(group).collect()
        })
        .unwrap_or_default();
    let group = on.and_then(|on| if let Picked::Words { group, .. } = on.picked { Some(group) } else { None });
    let area = on.and_then(On::picked_area).map(|r| corners(&r));
    json!({ "scanning": on.is_some(), "groups": groups, "picked": area.map(|area| json!({ "group": group, "area": area })) })
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;
