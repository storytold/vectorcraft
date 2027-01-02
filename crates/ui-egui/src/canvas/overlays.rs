//! The tools' overlay list on the canvas: the marks a tool draws (`ToolMarks`), the marquees, the settled
//! shared outlines and the Distance Guides (framework canvas controls), and the hover tips (`HoverTips`).
//!
//! `show` runs once per pass after the tool host took the pass's input, so the list
//! it shows is the one the tool just updated. None of these controls takes a press.

use std::sync::Arc;

use craft::behavior::{CanvasView, HitLevel, HitPriority, HitShape, PartKey, Sense};
use craft::draw::ui::{HandleStyle, PathOptionsSettings};
use craft::ui::canvas::{CanvasSpace, canvas_space, hud};
use craft::ui::canvas_controls::{Marquee, MarqueeLook, Measure, SelectionOutline, SmartGuides, path_runs};
use craft::ui::contract::{
    Animate as _, Common, Component, Cx, Input, MeasureCx, PaintUi, PartsCx, Politeness, Remember as _, Role, Show as _, announce,
};
use craft::ui::primitives::{Dashes, DataWidth, Draw, PaintShape, PaintSlot, StrokeWidth, TextRun};
use craft::ui::runtime::env::Label;
use craft::ui::style::{ComponentStyle, DataColor, Metrics, RuleLook, RuleWidth, StyleColor, StyleCx, TypeRole, UiTokens};
use craft_geom::BezPath;
use egui::{Color32, CornerRadius, Pos2, Rect as ScreenRect, Response, Vec2};
use vectorcraft_tools::Overlay;
use vectorcraft_tools::addons::tangent_circle::{OUTSIDE_ISOLATION, PATH_LOCKED};

use super::artboards::names_an_artboard;
use super::text_highlight::{Region, SelectedText, tint};
use super::{VectorcraftApp, tool_adapter};

/// The part key of a hover tip's disc.
const TIP: PartKey = PartKey::new("tip");
/// The radius of a gradient stop's chip, of its rim and of its selection ring, in points: a chip keeps one size at
/// every zoom.
const CHIP: f32 = 5.0;
const CHIP_RIM: f32 = 6.0;
const CHIP_RING: f32 = 8.0;
/// Where the Selection tool's rule badge and the loaded place cursor's file sit from the pointer, in points.
pub(super) const BADGE_OFFSET: Vec2 = Vec2::new(14.0, 14.0);

/// Shows `overlays` (the session's list, read after the tool host ran) over `extra` (the thread and gap overlays),
/// on the canvas of `space`. Inverted text is painted in `text_inversion`, below both; tinted text is painted with the
/// tool's marks, in the order of `overlays`.
pub(super) fn show(app: &VectorcraftApp, ui: &mut egui::Ui, space: &CanvasSpace, overlays: &[Overlay], extra: &[Overlay], text_inversion: PaintSlot) {
    let rect = space.view.rect;
    let options = super::selection::path_options(&app.session.prefs, app.session.tool_id());
    let in_gesture = tool_adapter::in_gesture(app, ui.ctx());
    let quiet = in_gesture || tool_adapter::view_tool_held(app);
    let overlays = visible_grid_marks(overlays, app.session.prefs.alignment_guides);
    let extra = visible_grid_marks(extra, app.session.prefs.alignment_guides);
    let (overlays, extra) = (overlays.as_ref(), extra.as_ref());
    announce_grid_snap(ui, overlays, in_gesture);
    announce_rotate_box_only(app, ui);
    let lists = [extra, overlays];
    let mut marks = std::borrow::Cow::Borrowed(overlays);
    if app.session.prefs.invert_text_selection
        && let Some(invert) = &app.services.invert_triangles
        && let Some(region) = Region::to_invert(overlays, &space.view)
    {
        super::paint_into(ui, text_inversion, |ui| {
            ui.push_id("selected-text", |ui| SelectedText::new(&region, invert).show_at(ui, rect));
        });
        marks = overlays.iter().filter(|o| !matches!(o, Overlay::TextSelection { .. })).cloned().collect();
    }
    let edit = app.session.active().map(|d| (d.uid, d.revision));
    let typing = app.canvas.type_editor.is_some_and(|editor| craft::ui::runtime::focus::has(ui.ctx(), editor));
    ui.push_id("tool-lines", |ui| {
        KeptLines { common: Common::new(), lists }.show_at(ui, rect);
    });
    // Only the overlays that are controls get a child `Ui`: a list of 10,000 path marks makes none.
    for (i, o) in extra.iter().chain(overlays).enumerate().filter(|(_, o)| is_control(o)) {
        ui.push_id(("tool-control", i), |ui| show_control(ui, rect, o));
    }
    for (i, list) in [extra, marks.as_ref()].into_iter().enumerate() {
        ui.push_id(("tool-marks", i), |ui| {
            ToolMarks { common: Common::new(), overlays: list, options, edit, typing }.show_at(ui, rect);
        });
    }
    // Over the marks, which run through it.
    super::value_box::show(ui, rect, overlays);
    ui.push_id("tool-tips", |ui| {
        HoverTips { common: Common::new(), lists, quiet }.show_at(ui, rect);
    });
}

/// Shows the text caret from `a` to `b` (document points), steady, where the text a drag holds over type goes.
pub(super) fn show_drop_caret(ui: &mut egui::Ui, rect: ScreenRect, (a, b): (craft_geom::Point, craft_geom::Point), at: usize) {
    let caret = [Overlay::TextCaret { a, b, dashed: false, at }];
    ui.push_id("drop-caret", |ui| {
        ToolMarks { common: Common::new(), overlays: &caret, options: PathOptionsSettings::default(), edit: None, typing: false }.show_at(ui, rect);
    });
}

/// Filter cached feedback with the current preference before painting or announcing it.
fn visible_grid_marks(overlays: &[Overlay], alignment_guides: bool) -> std::borrow::Cow<'_, [Overlay]> {
    if alignment_guides || !overlays.iter().any(|o| matches!(o, Overlay::GridSnapGuide { .. })) {
        std::borrow::Cow::Borrowed(overlays)
    } else {
        std::borrow::Cow::Owned(overlays.iter().filter(|o| !matches!(o, Overlay::GridSnapGuide { .. })).cloned().collect())
    }
}

/// Report changes in the snapped axes through the same status service as other canvas updates.
fn announce_grid_snap(ui: &egui::Ui, overlays: &[Overlay], in_gesture: bool) {
    let (mut horizontal, mut vertical) = (false, false);
    for overlay in overlays {
        if let Overlay::GridSnapGuide { a, b, .. } = overlay {
            horizontal |= a.y == b.y;
            vertical |= a.x == b.x;
        }
    }
    let axes = (horizontal, vertical);
    let id = ui.scope_id().with("grid-snap-feedback");
    let changed = ui.ctx().data_mut(|data| {
        let previous = data.get_temp::<(bool, bool)>(id).unwrap_or_default();
        if axes != previous {
            data.insert_temp(id, axes);
        }
        axes != previous
    });
    if changed {
        let text = match axes {
            (true, true) => tl!("Snapped to the horizontal and vertical gridlines"),
            (true, false) => tl!("Snapped to a horizontal gridline"),
            (false, true) => tl!("Snapped to a vertical gridline"),
            (false, false) if in_gesture => tl!("No longer aligned to the grid"),
            (false, false) => return,
        };
        announce(ui.ctx(), text, Politeness::Polite);
    }
}

/// Announces what a Rotate drag turns, the art or only its bounding box, when B changes it.
fn announce_rotate_box_only(app: &VectorcraftApp, ui: &egui::Ui) {
    let state = app.session.tool_rotating_box_only();
    let id = ui.scope_id().with("rotate-box-only-feedback");
    let previous = ui.ctx().data_mut(|data| {
        let previous = data.get_temp::<Option<bool>>(id).flatten();
        if state != previous {
            data.insert_temp(id, state);
        }
        previous
    });
    match (previous, state) {
        (Some(false) | None, Some(true)) => announce(ui.ctx(), tl!("Turning only the bounding box"), Politeness::Polite),
        (Some(true), Some(false)) => announce(ui.ctx(), tl!("Turning the artwork"), Politeness::Polite),
        _ => {}
    }
}

/// Whether `o` is shown as a framework control of its own ([`show_control`]) rather than painted by [`ToolMarks`],
/// [`KeptLines`] or, for inverted text, [`SelectedText`].
fn is_control(o: &Overlay) -> bool {
    match o {
        Overlay::Marquee(_)
        | Overlay::SelectionMarquee { .. }
        | Overlay::SharedPath { dash: None, .. }
        | Overlay::Outlines { .. }
        | Overlay::Distance { .. } => true,
        Overlay::Path { .. }
        | Overlay::SharedPath { dash: Some(_), .. }
        | Overlay::Band { .. }
        | Overlay::Line { .. }
        | Overlay::TextCaret { .. }
        | Overlay::Anchor { .. }
        | Overlay::CurvePoint { .. }
        | Overlay::Handle { .. }
        | Overlay::Label { .. }
        | Overlay::Measure { .. }
        | Overlay::ValueBox { .. }
        | Overlay::Highlight { .. }
        | Overlay::TextSelection { .. }
        | Overlay::Swatch { .. }
        | Overlay::GridLine { .. }
        | Overlay::GridSnapGuide { .. }
        | Overlay::HoverText { .. } => false,
    }
}

/// The framework control `o` stands for, if it is one: a marquee, a settled outline, a set of outlines or a distance.
fn show_control(ui: &mut egui::Ui, rect: ScreenRect, o: &Overlay) {
    match o {
        Overlay::Marquee(r) => {
            Marquee::rect(name(false), *r).look(MarqueeLook::Ants).show_at(ui, rect);
        }
        Overlay::SelectionMarquee { rect: r, enclosed, .. } => {
            let look = if *enclosed { MarqueeLook::Contrast(DataColor::new(Color32::WHITE)) } else { MarqueeLook::Ants };
            Marquee::rect(name(*enclosed), *r).look(look).show_at(ui, rect);
        }
        Overlay::SharedPath { path, color, dash: None } => {
            let paths = std::slice::from_ref(&**path);
            let revision = super::selection::outline_revision(paths, None, color);
            SelectionOutline::solid(Label::Empty, paths).color(data(*color)).revision(revision).show_at(ui, rect);
        }
        Overlay::Outlines { paths, color, revision } => {
            // The overlay's revision changes whenever its paths do, so the lines are stroked again only then or when
            // the view changes.
            SelectionOutline::solid(Label::Empty, paths).color(data(*color)).revision(*revision).show_at(ui, rect);
        }
        Overlay::Distance { .. } => {
            if let Some((measure, color)) = distance_measure(o) {
                SmartGuides::new(&[], std::slice::from_ref(&measure)).color(color).show_at(ui, rect);
            }
        }
        _ => {}
    }
}

/// The accessible name of a selection marquee: the rule it selects by.
fn name(enclosed: bool) -> Label {
    Label::from(badge_rule(enclosed).0)
}

/// The measure and the colour a [`Overlay::Distance`] is shown with; `None` for any other overlay.
fn distance_measure(o: &Overlay) -> Option<(Measure, DataColor)> {
    let Overlay::Distance { a, b, text, color } = o else { return None };
    Some((Measure::new(*a, *b).labelled(text.clone()), data(*color)))
}

/// The rule a selection marquee selects by and the one `E` switches to, as the badge names them.
fn badge_rule(enclosed: bool) -> (String, String) {
    let (current, other) = if enclosed { (tl!("Fully Enclosed"), tl!("Touching")) } else { (tl!("Touching"), tl!("Fully Enclosed")) };
    (current.to_string(), other.to_string())
}

/// Where the rule badge of a marquee whose pointer is at `pointer` is placed: beside it, kept inside the canvas.
fn badge_at(view: &CanvasView, pointer: craft_geom::Point) -> Pos2 {
    let wanted = view.to_screen(pointer) + BADGE_OFFSET;
    let rect = view.rect;
    Pos2::new(wanted.x.clamp(rect.min.x, rect.max.x), wanted.y.clamp(rect.min.y, rect.max.y))
}

/// Where the text carets of an overlay list are. The blink starts over when any of it changes (#6406).
#[derive(Clone, Debug, Default, PartialEq)]
struct CaretPlace {
    /// [`ToolMarks::edit`].
    edit: Option<(u64, u64)>,
    /// Whether the keys go to the caret ([`ToolMarks::takes_keys`]).
    keys: bool,
    /// Each mark's offset in the text and its top. The other end is left out: the direction tick's depends on the zoom.
    marks: Vec<(usize, craft_geom::Point)>,
}

/// The place of the text carets in the last pass, and the pass time since which they have been there.
#[derive(Clone, Default)]
struct CaretBlink {
    place: CaretPlace,
    since: f64,
}

fn data(c: [u8; 3]) -> DataColor {
    DataColor::new(Color32::from_rgb(c[0], c[1], c[2]))
}

pub(super) fn data_rgba(c: [u8; 4]) -> DataColor {
    DataColor::new(Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]))
}

/// The style of the tool marks.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
#[non_exhaustive]
pub struct ToolMarksStyle {
    #[style(metrics)]
    metrics: Metrics,
    /// A measure pill's fill and the rim of a stop chip.
    dark: StyleColor,
    /// Text on the pill.
    ink: StyleColor,
    caret: StyleColor,
    /// The selection ring of a stop chip.
    accent: StyleColor,
    /// Around a measure's text.
    pad: Vec2,
    radius: CornerRadius,
    /// The theme's small handle end: a handle end's side when the preferences give no anchor size.
    small: f32,
    /// The theme's large handle end: Large handle ends are bigger than the anchors as this is than `small`.
    large: f32,
}

/// The marks a tool draws over the document: paths, lines, anchors, handles, labels, highlights, measures and stop
/// chips ([`paint`]), and the Selection tool's rule badge.
#[derive(craft::ui::contract::Component, craft::ui::contract::Props)]
#[component(canvas_control, content_painter)]
struct ToolMarks<'a> {
    #[common]
    common: Common,
    overlays: &'a [Overlay],
    options: PathOptionsSettings,
    /// The active document's uid and revision: an edit that leaves the text caret in place, such as a forward
    /// Delete, starts its blink over too.
    edit: Option<(u64, u64)>,
    /// Whether the Type tool's editor has the focus, and not a panel's field or another control.
    typing: bool,
}

impl ToolMarks<'_> {
    /// Whether what the user types goes to the text caret: the editor and the window both have the focus.
    fn takes_keys(&self, ctx: &egui::Context) -> bool {
        self.typing && ctx.input(|i| i.focused)
    }

    /// Whether a text caret is on the canvas, so that its blink shows.
    fn caret_in(&self, view: &CanvasView, width: f32) -> bool {
        self.overlays.iter().any(|o| {
            let Overlay::TextCaret { a, b, dashed, .. } = o else { return false };
            // egui pads line segments by the full stroke width and paths by half.
            let margin = if *dashed { width } else { width / 2.0 };
            a != b && visible_run(view, *a, *b, view.rect.expand(margin)).is_some()
        })
    }
}

impl Component for ToolMarks<'_> {
    const ROLE: Role = Role::None;
    const INPUT: Input = Input::Display;
    const PARTS: bool = false;
    const STOPS: bool = false;
    const SHOWS_LABEL: bool = false;
    const OVERLAYS: bool = false;
    type Style = ToolMarksStyle;
    type Output = Response;

    fn style(cx: &StyleCx<'_>, _: ToolMarksStyleKey) -> ToolMarksStyle {
        let tokens = cx.tokens;
        ToolMarksStyle {
            metrics: Metrics::new(),
            dark: cx.color(tokens.color.overlay.halo),
            ink: cx.color(tokens.color.text.on_picture),
            caret: cx.color(tokens.color.overlay.caret),
            accent: cx.color(tokens.color.accent.indicator),
            pad: Vec2::new(tokens.space.pad.control, tokens.space.gap.tight),
            radius: UiTokens::corner(tokens.shape.radius.control),
            small: tokens.size.handle.sm,
            large: cx.handle().side,
        }
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> Vec2 {
        Vec2::ZERO
    }

    fn update(&mut self, cx: &mut Cx<'_, Self>) {
        let marks = self.overlays.iter().filter_map(|o| if let Overlay::TextCaret { a, at, .. } = o { Some((*at, *a)) } else { None }).collect();
        let place = CaretPlace { edit: self.edit, keys: self.takes_keys(&cx.ctx), marks };
        let now = cx.now();
        let blink = cx.memory::<CaretBlink>();
        if blink.place != place {
            *blink = CaretBlink { place, since: now };
        }
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let Some(space) = canvas_space(&cx.env) else { return };
        let _painter = ui.content_painter(cx);
        // The carets blink as the framework's text fields do, which asks for a pass only when they turn on or off. They
        // stay on while the keys go elsewhere.
        let blinks = self.takes_keys(&cx.ctx) && self.caret_in(&space.view, ui.draw().width(StrokeWidth::Thick));
        let carets = !blinks || cx.blink(cx.recall::<CaretBlink>().since);
        let shown = self.overlays.iter().filter(|o| carets || !matches!(o, Overlay::TextCaret { .. }));
        paint(&ui.draw(), &space.view, shown, &self.options, cx.style);
        for o in self.overlays {
            if let Overlay::SelectionMarquee { enclosed, pointer, .. } = o {
                let (current, other) = badge_rule(*enclosed);
                hud(cx, badge_at(&space.view, *pointer), &[(Label::from(current), format!("E: {other}"))]);
            }
        }
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

/// Paints the marks of `overlays` through `draw` in `view`; the marquees, shared paths, outlines and distances are controls
/// of their own and paint nothing here.
// PLAN: contract cv.S14 gives `paint(draw, view, overlays, options)`; the pill, ink and ring colours come from the theme, so the style goes too.
fn paint<'a>(
    draw: &Draw<'_>,
    view: &CanvasView,
    overlays: impl IntoIterator<Item = &'a Overlay>,
    options: &PathOptionsSettings,
    style: &ToolMarksStyle,
) {
    let mut carets = Vec::new();
    for o in overlays {
        match o {
            Overlay::Path { path, color, width, dashed } => {
                for (points, closed) in path_runs(view, path) {
                    stroke_run(draw, points, closed, *dashed, DataWidth::points(*width), data(*color));
                }
            }
            Overlay::Line { a, b, color, dashed: true } => {
                let pattern = draw.dashes();
                let margin = pattern.dash + pattern.gap + draw.width(StrokeWidth::Thin);
                if let Some((run, from)) = visible_run(view, *a, *b, view.rect.expand(margin)) {
                    draw.dashed(&run, dashes_from(pattern, from), StrokeWidth::Thin, data(*color));
                }
            }
            Overlay::Line { a, b, color, dashed: false } => {
                thin_line(draw, view, *a, *b, data(*color));
            }
            Overlay::TextCaret { a, b, dashed, .. } => {
                if *dashed {
                    let pattern = draw.dashes();
                    let margin = pattern.dash + pattern.gap + draw.width(StrokeWidth::Thick);
                    if let Some((run, from)) = visible_run(view, *a, *b, view.rect.expand(margin)) {
                        let pattern = dashes_from(pattern, from);
                        draw.dashed(&run, pattern, StrokeWidth::Thick, style.dark);
                        carets.push((run, Some(pattern)));
                    }
                } else {
                    let run = [view.to_screen(*a), view.to_screen(*b)];
                    draw.stroke_path(run.to_vec(), StrokeWidth::Thick, style.dark);
                    carets.push((run, None));
                }
            }
            Overlay::GridLine { a, b, color } => {
                thin_line(draw, view, *a, *b, data_rgba(*color));
            }
            Overlay::GridSnapGuide { a, b, color } => {
                // One-pixel line dashes can disappear when a view puts them between physical pixels.
                let [red, green, blue] = *color;
                let look = RuleLook { color: Color32::from_rgb(red, green, blue), width: RuleWidth::Points(draw.width(StrokeWidth::Thin)) };
                draw.dotted_rule_with(&look, view.to_screen(*a), view.to_screen(*b), draw.dashes().gap);
            }
            Overlay::Anchor { p, color, filled, size } => {
                let size = options.anchor_size.unwrap_or(*size);
                let shape = PaintShape::Rect(ScreenRect::from_center_size(view.to_screen(*p), Vec2::splat(size)), CornerRadius::ZERO);
                marker(draw, &shape, data(*color), *filled);
            }
            Overlay::CurvePoint { p, color, filled, size } => {
                let size = options.anchor_size.unwrap_or(*size);
                marker(draw, &PaintShape::Circle(view.to_screen(*p), size / 2.0), data(*color), *filled);
            }
            Overlay::Handle { p, color } => handle_end(draw, view.to_screen(*p), data(*color), options, style),
            // The pasteboard names an artboard, so its label is not drawn twice.
            Overlay::Label { text, .. } if names_an_artboard(text) => {}
            Overlay::Label { p, text, color } => {
                let text = match text.as_str() {
                    OUTSIDE_ISOLATION | PATH_LOCKED => crate::i18n::msg(text),
                    _ => crate::panels::label_or_name(text, true).to_string(),
                };
                let run = TextRun::new(text).role(TypeRole::Caption).data_color(data(*color));
                let layout = draw.layout(&run, f32::INFINITY);
                draw.galley(view.to_screen(*p) + Vec2::new(8.0, -14.0), &layout);
            }
            Overlay::Highlight { quad, color } => {
                draw.data_fill(&PaintShape::Polygon(quad.iter().map(|q| view.to_screen(*q)).collect()), data_rgba(*color));
            }
            Overlay::Measure { p, text } => {
                let layout = draw.layout(&TextRun::new(text.as_str()).role(TypeRole::Caption).color(style.ink), f32::INFINITY);
                let at = view.to_screen(*p) + BADGE_OFFSET;
                draw.fill(&PaintShape::Rect(ScreenRect::from_min_size(at, layout.size() + 2.0 * style.pad), style.radius), style.dark);
                draw.galley(at + style.pad, &layout);
            }
            Overlay::Swatch { p, color, selected } => {
                // A white disc under the colour shows its opacity; a dark rim keeps it readable on any art.
                let c = view.to_screen(*p);
                draw.data_fill(&PaintShape::Circle(c, CHIP_RIM), DataColor::new(Color32::WHITE));
                draw.data_fill(&PaintShape::Circle(c, CHIP), data_rgba(*color));
                draw.stroke(&PaintShape::Circle(c, CHIP_RIM), StrokeWidth::Thin, style.dark);
                if *selected {
                    draw.stroke(&PaintShape::Circle(c, CHIP_RING), StrokeWidth::Medium, style.accent);
                }
            }
            Overlay::TextSelection { quad } => tint(draw, view, quad),
            // Controls of their own, a kept line, or a tip: nothing to paint here.
            Overlay::Marquee(_)
            | Overlay::SelectionMarquee { .. }
            | Overlay::SharedPath { .. }
            | Overlay::Band { .. }
            | Overlay::Outlines { .. }
            | Overlay::Distance { .. }
            | Overlay::ValueBox { .. }
            | Overlay::HoverText { .. } => {}
        }
    }
    for (run, pattern) in carets {
        if let Some(pattern) = pattern {
            draw.dashed(&run, pattern, StrokeWidth::Thin, style.caret);
        } else {
            draw.stroke_path(run.to_vec(), StrokeWidth::Thin, style.caret);
        }
    }
}

/// The style of the kept lines: the theme's dashed line.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
#[non_exhaustive]
pub struct KeptLinesStyle {
    #[style(metrics)]
    metrics: Metrics,
    /// The length of a dash and of the gap after it.
    dash: f32,
    gap: f32,
    /// The width of a dashed line.
    medium: f32,
}

/// The bands ([`Overlay::Band`]) and dashed shared paths ([`Overlay::SharedPath`]) of the tools, each drawn as a mesh
/// that is kept from pass to pass while its path stays the same allocation and nothing else it is made from changes:
/// a step of a long drag tessellates only the pieces it changed.
#[derive(craft::ui::contract::Component, craft::ui::contract::Props)]
#[component(canvas_control, content_painter)]
struct KeptLines<'a> {
    #[common]
    common: Common,
    lists: [&'a [Overlay]; 2],
}

/// How a kept line is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LineLook {
    /// Solid, as wide as `0` screen points, with round ends.
    Band(f32),
    /// In the theme's dashes, whose pattern starts `0` document units before the line does.
    Dashed(f64),
}

/// One line as the tool gave it, and the mesh that draws it.
#[derive(Clone)]
struct KeptLine {
    path: Arc<BezPath>,
    color: [u8; 3],
    look: LineLook,
    mesh: Arc<egui::Mesh>,
}

/// What every mesh of [`KeptMeshes`] is made from besides its line.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LinesKey {
    view: CanvasView,
    pixels_per_point: f32,
    options: egui::epaint::TessellationOptions,
    dashes: Dashes,
    dashed_width: f32,
}

/// The lines [`KeptLines`] drew in the last pass, in order.
#[derive(Clone, Default)]
struct KeptMeshes {
    key: Option<LinesKey>,
    lines: Vec<KeptLine>,
}

impl KeptMeshes {
    /// Takes the lines of `lists` for `key`. A line keeps the mesh of the one at its place in the last pass when that
    /// one has the same shared path, color and look under the same key.
    fn update(&mut self, lists: &[&[Overlay]], key: LinesKey) {
        if self.key != Some(key) {
            self.lines.clear();
            self.key = Some(key);
        }
        let mut count = 0;
        for (path, color, look) in lists.iter().flat_map(|list| list.iter()).filter_map(kept_line) {
            let kept = self.lines.get(count).is_some_and(|l| Arc::ptr_eq(&l.path, path) && l.color == color && l.look == look);
            if !kept {
                let shapes = line_shapes(path, color, look, &key);
                let mesh = Arc::new(super::selection::tessellate(shapes, key.pixels_per_point, key.options, key.view.rect));
                let line = KeptLine { path: Arc::clone(path), color, look, mesh };
                match self.lines.get_mut(count) {
                    Some(at) => *at = line,
                    None => self.lines.push(line),
                }
            }
            count += 1;
        }
        self.lines.truncate(count);
    }
}

/// The path, color and look of an overlay that [`KeptLines`] draws, else `None`.
fn kept_line(o: &Overlay) -> Option<(&Arc<BezPath>, [u8; 3], LineLook)> {
    match o {
        Overlay::Band { path, color, width } => Some((path, *color, LineLook::Band(*width))),
        Overlay::SharedPath { path, color, dash: Some(from) } => Some((path, *color, LineLook::Dashed(*from))),
        _ => None,
    }
}

/// Whether the step `to` turns from the step `from` by more than 20°. The miter of a smaller turn reaches at most 1.6%
/// past the round edge of a band.
fn turns_sharply(from: Vec2, to: Vec2) -> bool {
    const COS_20_DEGREES: f32 = 0.939_692_6;
    from.dot(to) < from.length() * to.length() * COS_20_DEGREES
}

/// The shapes that draw `path` with `look`. A band is a line with a disc on each end and on each sharp corner, where
/// the line is parted: a stroked line joins its corners with a miter or cuts them off. At a shallow turn, the band
/// keeps a miter that reaches slightly past the round footprint, by about 0.7% of the width at a 19 degree turn.
fn line_shapes(path: &BezPath, color: [u8; 3], look: LineLook, key: &LinesKey) -> Vec<egui::Shape> {
    let color = data(color).0;
    let mut shapes = vec![];
    for (points, _) in path_runs(&key.view, path) {
        match look {
            LineLook::Band(width) => {
                let disc = |c: Pos2| egui::Shape::circle_filled(c, width / 2.0, color);
                shapes.extend(points.first().map(|start| disc(*start)));
                let mut run = vec![];
                for (i, &p) in points.iter().enumerate() {
                    run.push(p);
                    let turns = i > 0 && points.get(i + 1).is_some_and(|next| turns_sharply(p - points[i - 1], *next - p));
                    if turns || i + 1 == points.len() {
                        shapes.push(egui::Shape::line(std::mem::replace(&mut run, vec![p]), egui::Stroke::new(width, color)));
                        shapes.push(disc(p));
                    }
                }
            }
            LineLook::Dashed(from) => {
                let pattern = dashes_from(key.dashes, from * key.view.zoom);
                // What is left of a dash that starts before the line does.
                let left = pattern.phase - pattern.gap;
                if left > 0.0 {
                    shapes.push(egui::Shape::line(run_start(&points, left), egui::Stroke::new(key.dashed_width, color)));
                }
                shapes.extend(craft::ui::primitives::dashed(&points, pattern, key.dashed_width, color, key.view.rect));
            }
        }
    }
    shapes
}

/// The first `length` points of the line through `points`.
fn run_start(points: &[Pos2], length: f32) -> Vec<Pos2> {
    let mut left = length;
    let mut out: Vec<Pos2> = points.first().copied().into_iter().collect();
    for w in points.windows(2) {
        let step = w[0].distance(w[1]);
        if step >= left {
            out.push(w[0] + (w[1] - w[0]) * (left / step));
            break;
        }
        out.push(w[1]);
        left -= step;
    }
    out
}

impl Component for KeptLines<'_> {
    const ROLE: Role = Role::None;
    const INPUT: Input = Input::Display;
    const PARTS: bool = false;
    const STOPS: bool = false;
    const SHOWS_LABEL: bool = false;
    const OVERLAYS: bool = false;
    type Style = KeptLinesStyle;
    type Output = Response;

    fn style(cx: &StyleCx<'_>, _: KeptLinesStyleKey) -> KeptLinesStyle {
        let stroke = &cx.tokens.stroke;
        KeptLinesStyle { metrics: Metrics::new(), dash: stroke.dash, gap: stroke.dash_gap, medium: stroke.medium }
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> Vec2 {
        Vec2::ZERO
    }

    fn update(&mut self, cx: &mut Cx<'_, Self>) {
        let Some(space) = canvas_space(&cx.env) else { return };
        let key = LinesKey {
            view: space.view,
            pixels_per_point: cx.ctx.pixels_per_point(),
            options: cx.ctx.tessellation_options(|options| *options),
            dashes: Dashes::new(cx.style.dash, cx.style.gap),
            dashed_width: cx.style.medium,
        };
        cx.memory::<KeptMeshes>().update(&self.lists, key);
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let painter = ui.content_painter(cx);
        for line in &cx.recall::<KeptMeshes>().lines {
            painter.painter.add(egui::Shape::Mesh(Arc::clone(&line.mesh)));
        }
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

/// Strokes `points`, closed back to the first when `closed`, solid or in the theme's dashes.
fn stroke_run(
    draw: &Draw<'_>,
    mut points: Vec<Pos2>,
    closed: bool,
    dashed: bool,
    width: impl Into<craft::ui::primitives::DataStrokeWidth>,
    color: DataColor,
) {
    if closed {
        points.extend(points.first().copied());
    }
    if dashed {
        draw.dashed(&points, draw.dashes(), width, color);
    } else {
        draw.stroke(&PaintShape::Path(points), width, color);
    }
}

/// Strokes the solid thin line from document point `a` to `b`. A line that leaves the canvas is clipped to it
/// ([`visible_run`]): an end far off it, as the center of curvature of a nearly straight curve is, has no exact `f32`
/// position.
pub(super) fn thin_line(draw: &Draw<'_>, view: &CanvasView, a: craft_geom::Point, b: craft_geom::Point, color: DataColor) {
    let clip = view.rect.expand(draw.width(StrokeWidth::Thin));
    let ends = [view.to_screen(a), view.to_screen(b)];
    let run = if ends.iter().all(|end| clip.contains(*end)) { Some(ends) } else { visible_run(view, a, b, clip).map(|(run, _)| run) };
    if let Some(run) = run {
        stroke_run(draw, run.to_vec(), false, false, StrokeWidth::Thin, color);
    }
}

/// The part inside `clip` of the screen line that `view` draws from document point `a` to `b`, with how far along the
/// whole line that part starts, in points. The line is clipped in `f64`, so a line millions of points long keeps its
/// part on the canvas. None when no part of it is inside `clip`, or when an end does not map to a finite point.
pub(super) fn visible_run(view: &CanvasView, a: craft_geom::Point, b: craft_geom::Point, clip: ScreenRect) -> Option<([Pos2; 2], f64)> {
    let affine = view.affine();
    let (a, b) = (affine * a, affine * b);
    if !(a.is_finite() && b.is_finite()) {
        return None;
    }
    let screen = |p: craft_geom::Point| Pos2::new(p.x as f32, p.y as f32);
    // Halved, so ends near the largest `f64` do not overflow.
    let half = b.to_vec2() * 0.5 - a.to_vec2() * 0.5;
    let length = half.hypot();
    if length == 0.0 {
        let c = screen(a);
        return clip.contains(c).then_some(([c, c], 0.0));
    }
    let u = half / length;
    // The run is measured from the point of the line nearest the middle of `clip`, so the clipped ends keep their
    // precision when the line's ends are far off.
    // That point is found from the line's distance to the middle, taken from the cross product of its ends, so a line
    // whose ends are far off and not on one diagonal keeps its place on the canvas.
    let c = craft_geom::Point::new(f64::from(clip.center().x), f64::from(clip.center().y));
    let offset = (half.cross(c.to_vec2()) + 2.0 * exact_cross(a.to_vec2() * 0.5, b.to_vec2() * 0.5)) / length;
    let origin = if offset.is_finite() { c - craft_geom::Vec2::new(-u.y, u.x) * offset } else { a + u * (c - a).dot(u) };
    let (mut s0, mut s1) = ((a - origin).dot(u), (b - origin).dot(u));
    let start = s0;
    let axes = [(origin.x, u.x, f64::from(clip.left()), f64::from(clip.right())), (origin.y, u.y, f64::from(clip.top()), f64::from(clip.bottom()))];
    for (at, step, lo, hi) in axes {
        if step == 0.0 {
            if at < lo || at > hi {
                return None;
            }
        } else {
            let (enter, leave) = ((lo - at) / step, (hi - at) / step);
            s0 = s0.max(enter.min(leave));
            s1 = s1.min(enter.max(leave));
        }
    }
    if s0 > s1 {
        return None;
    }
    Some(([screen(origin + u * s0), screen(origin + u * s1)], s0 - start))
}

/// `p.x * q.y - p.y * q.x`, with the rounding error of the second product added back (Kahan's method), so two far-off
/// points whose products nearly cancel keep the small difference between them.
fn exact_cross(p: craft_geom::Vec2, q: craft_geom::Vec2) -> f64 {
    let w = p.y * q.x;
    let error = (-p.y).mul_add(q.x, w);
    p.x.mul_add(q.y, -w) + error
}

/// `pattern` for a run that starts `from` points along its line, so its dashes fall where the whole line has them.
fn dashes_from(pattern: Dashes, from: f64) -> Dashes {
    let period = f64::from(pattern.dash) + f64::from(pattern.gap);
    if !(period.is_finite() && period > 0.0 && from.is_finite()) {
        return pattern;
    }
    let phase = (f64::from(pattern.phase) - from).rem_euclid(period);
    pattern.phase(phase as f32)
}

/// An anchor or curve point: filled in `color` when selected, else a white body with a `color` edge.
fn marker(draw: &Draw<'_>, shape: &PaintShape, color: DataColor, filled: bool) {
    draw.data_fill(shape, if filled { color } else { DataColor::new(Color32::WHITE) });
    if !filled {
        draw.stroke(shape, StrokeWidth::Thin, color);
    }
}

/// A direction handle's end at `c`: a solid dot, a hollow one or a larger solid one, sized with the anchors
/// ([`handle_end_side`](super::selection::handle_end_side)).
fn handle_end(draw: &Draw<'_>, c: Pos2, color: DataColor, options: &PathOptionsSettings, style: &ToolMarksStyle) {
    let anchor = options.anchor_size.unwrap_or(style.small);
    let r = super::selection::handle_end_side(options.handles, anchor, style.small, style.large) / 2.0;
    match options.handles {
        HandleStyle::Hollow => marker(draw, &PaintShape::Circle(c, r), color, false),
        _ => draw.data_fill(&PaintShape::Circle(c, r), color),
    }
}

/// The tooltip discs of the tools' [`Overlay::HoverText`] regions on the screen under `view`, with their English
/// text; none while `quiet`. A disc without a finite, positive size is dropped.
fn tip_regions(lists: &[&[Overlay]], view: &CanvasView, quiet: bool) -> Vec<(HitShape, &'static str)> {
    if quiet {
        return vec![];
    }
    let discs = lists.iter().flat_map(|list| list.iter());
    discs
        .filter_map(|o| {
            let Overlay::HoverText { center, radius, text } = o else { return None };
            let (c, r) = (view.to_screen(*center), (*radius * view.zoom) as f32);
            (r.is_finite() && r > 0.0 && c.is_finite()).then(|| (HitShape::circle(c, r), *text))
        })
        .collect()
}

/// The style of the hover tips: none of its own.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
#[non_exhaustive]
pub struct HoverTipsStyle {
    #[style(metrics)]
    metrics: Metrics,
}

/// The tooltips of the tool's [`Overlay::HoverText`] regions. Each region is a hover-only part, so the tool keeps its
/// clicks and drags, and the framework shows its text after the usual delay and not during a press. The parts lie
/// under the artboard names of the pasteboard, which a press takes first, and are not declared while a gesture runs
/// or Space lends a view tool, where a click does something else.
#[derive(craft::ui::contract::Component, craft::ui::contract::Props)]
#[component(canvas_control)]
struct HoverTips<'a> {
    #[common]
    common: Common,
    lists: [&'a [Overlay]; 2],
    quiet: bool,
}

impl Component for HoverTips<'_> {
    const ROLE: Role = Role::None;
    const STOPS: bool = false;
    const SHOWS_LABEL: bool = false;
    const OVERLAYS: bool = false;
    type Style = HoverTipsStyle;
    type Output = Response;

    fn style(_: &StyleCx<'_>, _: HoverTipsStyleKey) -> HoverTipsStyle {
        HoverTipsStyle { metrics: Metrics::new() }
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> Vec2 {
        Vec2::ZERO
    }

    fn parts(&mut self, _: ScreenRect, cx: &mut PartsCx<'_, Self>) {
        let Some(space) = canvas_space(&cx.env) else { return };
        for (i, (shape, text)) in tip_regions(&self.lists, &space.view, self.quiet).into_iter().enumerate() {
            cx.part(TIP.at(i as u64), shape)
                .sense(Sense::HOVER)
                .priority(HitPriority::new(HitLevel::Background, 1))
                .tooltip(Label::from(crate::i18n::note(crate::i18n::current(), text)))
                .pointer_only("a hint for the pointer; the tool's own marks carry the same facts");
        }
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

#[cfg(test)]
mod tests;
