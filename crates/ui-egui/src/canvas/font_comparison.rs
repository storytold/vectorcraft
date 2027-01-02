//! Compare Fonts on the canvas: copies of one text object, each in one of the fonts to compare,
//! beside the text itself. A click on a copy (or Enter while it has the focus) keeps its font
//! (`text.keepFont`) once its picture shows; Escape or Cancel ends the comparison and
//! leaves the text as it was.
//!
//! The copies are drawn over the canvas and are no objects: while fonts are compared the document,
//! its file, its exports, the Layers panel and the undo history hold nothing of them. The comparison
//! ends when its text or thread changes, any frame or ancestor becomes locked or hidden, a
//! compared font becomes unavailable, the editing view changes, or the document is reverted,
//! closed, or switched.
//!
//! The text is set in one font per frame, each font once, and again when Enable Missing Glyph
//! Protection, fonts, hyphenation exceptions, or document rendering resources change. Worker threads
//! draw the pictures again when the view turns or zooms.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use craft::behavior::overlay::{Align, Side};
use craft::behavior::{Metrics, Proposal, Sense};
use craft::color_ui::display::DisplayTransform;
use craft::ui::bars::{Bar, BarKind};
use craft::ui::buttons::Button;
use craft::ui::canvas::{CanvasSpace, ViewCommands, ViewRequest};
use craft::ui::contract::overlay::{Anchor, Dismiss, Outside, Overlay, Place};
use craft::ui::contract::{
    Bind, Common, Component, Cx, Focus as _, Input, MeasureCx, NoValue, Outcome, PaintUi, Pointer as _, Politeness, Props as _, Role, Show as _,
    ShowContainer as _, announce,
};
use craft::ui::display::Text;
use craft::ui::popover::Popover;
use craft::ui::primitives::{
    LoadFailure, LoadedPicture, PaintShape, Priority, Revision, StrokeWidth, TextRun, TextureState, ThumbPaint, ThumbRender, ThumbRequest,
    ThumbSource, ThumbnailOptions, Thumbnails,
};
use craft::ui::runtime::env::Env;
use craft::ui::runtime::focus::{self, ActivateKeys, FocusTarget, KeyUse};
use craft::ui::runtime::pointer;
use craft::ui::style::{ComponentStyle, Corners, DataColor, FocusLook, StyleColor, StyleCx, SurfaceKind, TypeRole};
use craft_geom::{Affine, Rect as DocRect};
use egui::{Color32, CornerRadius, Id, Pos2, Rect, Response, Ui, Vec2, pos2, vec2};
use serde_json::{Value, json};
use vectorcraft_color::cms::Cms;
use vectorcraft_doc::{CompositeFont, Document, Node, NodeId, NodeKind};
use vectorcraft_engine::cmd::comparefonts::{ComparedText, Comparison, FontChoice, check_frame_access, frames, text_in_font};
use vectorcraft_render::effects::stroke::{trim_key, with_trim_inner_lobes};
use vectorcraft_text::FontDb;
use vectorcraft_tools::{Mods, ToolKey};

use crate::VectorcraftApp;
use crate::display_profile::{Backdrop, DisplayProfile, color32, convert_over};
use crate::ink_retry::InkRetry;

/// The name of the store of the copies' pictures.
const PICTURES: &str = "vc-font-comparison";
/// The longest side of a copy's picture, in pixels: a copy larger than this on the screen is scaled up.
const MAX_PICTURE: u32 = 2048;
/// The most missing characters a copy's label lists.
const LISTED: usize = 8;
/// The most fits when opening a comparison.
const MAX_FITS: usize = 5;

/// The comparison on the canvas.
#[derive(Clone, Debug)]
pub(crate) struct FontComparison {
    /// Tells its pictures from those of earlier comparisons.
    serial: u64,
    comparison: Comparison,
    /// The document snapshot used for the copies.
    doc: Arc<Document>,
    /// The document's uid and revert count at the start.
    document: (u64, u64),
    /// The isolated object and the opacity mask being viewed at the start.
    editing_view: (Option<NodeId>, Option<NodeId>),
    /// The text's frames as the comparison started.
    frames: Vec<(NodeId, Arc<Node>)>,
    /// What the copies are set with, which keeping a font follows too: Enable Missing Glyph Protection
    /// and the fonts and hyphenation exceptions (`shared_layout_inputs`).
    protect: bool,
    layout: u64,
    plugins: u64,
    /// The text in each font so far, in the order of the fonts.
    copies: Vec<ComparedText>,
    /// It has been on the screen: the first frame only shows the bar.
    shown: bool,
    /// The control that held focus on the first frame.
    opening_focus: Option<Id>,
    fits_left: usize,
    /// Overflow in screen points before the last fit.
    last_overflow: f32,
    /// Initial focus has been handled.
    focused: bool,
    /// The pictures are being drawn, so the focus is settled once they are ready.
    focus_due: bool,
    /// The card that has the focus, or had it before its picture was drawn again.
    restore_focus: Option<Id>,
    /// The last settled result announced for these pictures.
    announced_pictures: Option<PictureOutcome>,
    #[cfg(test)]
    fail_pictures: bool,
}

/// A serial no comparison had yet.
fn next_serial() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl FontComparison {
    /// The comparison `p` asks for (`text.compareFonts`'s params) in the front document.
    fn new(app: &VectorcraftApp, p: &Value) -> Result<Self, String> {
        let comparison = Comparison::parse(&app.session, p).map_err(|e| e.to_string())?;
        let st = app.session.active().ok_or(tl!("No document is open"))?;
        let frames = frames(&st.doc, comparison.id).into_iter().filter_map(|id| Some((id, st.doc.node_arc(id)?.clone()))).collect();
        Ok(Self {
            serial: next_serial(),
            comparison,
            doc: st.doc.clone(),
            document: (st.uid, st.reverts),
            editing_view: (st.isolation, st.shown_mask()),
            frames,
            protect: app.session.prefs.missing_glyph_protection,
            layout: vectorcraft_text::shared_layout_inputs(),
            plugins: vectorcraft_render::effects::plugin_revision(),
            copies: vec![],
            shown: false,
            opening_focus: None,
            fits_left: MAX_FITS,
            last_overflow: f32::INFINITY,
            focused: false,
            focus_due: true,
            restore_focus: None,
            announced_pictures: None,
            #[cfg(test)]
            fail_pictures: false,
        })
    }

    /// Checks that the compared text and fonts are still available.
    fn holds(&self, app: &VectorcraftApp) -> bool {
        let Some(st) = app.session.active() else { return false };
        if (st.uid, st.reverts) != self.document || (st.isolation, st.shown_mask()) != self.editing_view {
            return false;
        }
        let doc = &st.doc;
        let ids = || self.frames.iter().map(|(id, _)| *id);
        // Deselecting new art can end its artboard lock exemption without replacing the document.
        if check_frame_access(doc, ids()).is_err() {
            return false;
        }
        if !Arc::ptr_eq(doc, &self.doc)
            && ((self.doc.text_threads != doc.text_threads && !ids().eq(frames(doc, self.comparison.id)))
                || !self.frames.iter().all(|(id, was)| doc.node_arc(*id).is_some_and(|now| Arc::ptr_eq(now, was) || now == was)))
        {
            return false;
        }
        let composite_changed = !Arc::ptr_eq(doc, &self.doc) && self.doc.composite_fonts != doc.composite_fonts;
        if composite_changed
            && self.comparison.fonts.iter().any(|font| {
                CompositeFont::named(&self.doc.composite_fonts, &font.font).is_some()
                    && CompositeFont::named(&doc.composite_fonts, &font.font).is_none()
            })
        {
            return false;
        }
        if composite_changed || self.layout != vectorcraft_text::shared_layout_inputs() {
            let _lent = FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
            return self
                .comparison
                .fonts
                .iter()
                .all(|font| FontChoice::parse(&font.keep_params(self.comparison.id), "text.keepFont").is_ok_and(|current| current == *font));
        }
        true
    }

    /// Invalidates copies when layout or rendering inputs change.
    fn follow(&mut self, doc: &Arc<Document>, protect: bool) {
        let layout = vectorcraft_text::shared_layout_inputs();
        let plugins = vectorcraft_render::effects::plugin_revision();
        let changed = !Arc::ptr_eq(&self.doc, doc)
            && (self.doc.composite_fonts != doc.composite_fonts
                || self.doc.color_profiles != doc.color_profiles
                || self.doc.color_mode != doc.color_mode
                || self.doc.canvas != doc.canvas
                || self.doc.swatches != doc.swatches
                || self.doc.swatch_groups != doc.swatch_groups
                || self.doc.tint_sources != doc.tint_sources
                || self.doc.spot_use_lab != doc.spot_use_lab
                || self.doc.patterns != doc.patterns
                || self.doc.symbols != doc.symbols
                || self.doc.images != doc.images
                || self.doc.unknown != doc.unknown
                || self.doc.brush_plate != doc.brush_plate
                || self.doc.setup != doc.setup
                || self.doc.raster_effects != doc.raster_effects
                || self.doc.raster_effects_ppi != doc.raster_effects_ppi);
        self.doc = doc.clone();
        if changed || (self.protect, self.layout, self.plugins) != (protect, layout, plugins) {
            (self.protect, self.layout, self.plugins) = (protect, layout, plugins);
            self.copies.clear();
            self.focus_due = true;
            self.serial = next_serial();
            self.announced_pictures = None;
        }
    }

    /// Whether the text is set in every font.
    fn ready(&self) -> bool {
        self.copies.len() == self.comparison.fonts.len()
    }

    /// Sets the text in the next font. False when it can't be.
    fn set_next(&mut self) -> bool {
        let Some(font) = self.comparison.fonts.get(self.copies.len()) else { return true };
        let copy = text_in_font(&self.doc, self.comparison.id, font, self.protect);
        let set = copy.is_some();
        self.copies.extend(copy);
        set
    }
}

/// Returns the reason the canvas cannot show a comparison.
pub(crate) fn unavailable(app: &VectorcraftApp) -> Option<&'static str> {
    if app.ui.presenting() {
        Some(tl!("Compare Fonts is unavailable in Presentation Mode"))
    } else if crate::menus::home_covers_document(app) {
        Some(tl!("Open the document canvas to compare fonts"))
    } else {
        None
    }
}

/// Starts a canvas comparison after ending any active Type tool edit.
pub(crate) fn start(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    if app.session.tool_composing() {
        return Err(tl!("Finish typing the text before you compare fonts").to_owned());
    }
    if let Some(reason) = unavailable(app) {
        return Err(reason.to_owned());
    }
    let id = Comparison::parse(&app.session, p).map_err(|e| e.to_string())?.id;
    let view = app.view_info();
    if app.session.tool_ime_target(view).is_some() {
        let ended = app.session.tool_key(ToolKey::Escape, Mods::default(), view);
        super::apply_requests(app, ended);
    }
    // Ending the edit may change the selection, not what is compared.
    let comparison = FontComparison::new(app, &json!({"id": id.0, "fonts": p["fonts"]}))?;
    end(app);
    app.canvas.font_comparison = Some(comparison);
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
    Ok(json!({"id": id.0}))
}

/// Whether fonts are being compared.
pub(crate) fn active(app: &VectorcraftApp) -> bool {
    app.canvas.font_comparison.is_some()
}

/// Ends the comparison and frees its pictures; the document stays as it is. False when there is none.
pub(crate) fn end(app: &mut VectorcraftApp) -> bool {
    let ended = app.canvas.font_comparison.take().is_some();
    if ended && let Some(ctx) = &app.ui_ctx {
        pictures(ctx).retain(ctx, |_| false);
        ctx.request_repaint();
    }
    ended
}

/// Ends the comparison for the user's Escape or Cancel and says so. False when there is none.
pub(crate) fn cancel(app: &mut VectorcraftApp) -> bool {
    let ended = end(app);
    if ended {
        tell(app, "Compare Fonts canceled");
    }
    ended
}

/// Shows `message`, an English text, in the status bar and announces its translation.
fn tell(app: &mut VectorcraftApp, message: &str) {
    if let Some(ctx) = &app.ui_ctx {
        announce(ctx, crate::i18n::msg(message), Politeness::Polite);
    }
    app.status(message);
}

/// Shows `warnings` in the status bar and announces them, each translated by itself.
fn tell_warnings(app: &mut VectorcraftApp, warnings: &[String]) {
    if let Some(ctx) = &app.ui_ctx {
        announce(ctx, crate::i18n::msg_list(warnings), Politeness::Polite);
    }
    app.show_warnings(warnings);
}

/// Ends a comparison when its canvas is covered or its inputs change.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(comparison) = &app.canvas.font_comparison else { return };
    let message = if app.ui.presenting() {
        "Compare Fonts ended because Presentation Mode started"
    } else if crate::menus::home_covers_document(app) {
        "Compare Fonts ended because the Home screen opened"
    } else if !comparison.holds(app) {
        "Compare Fonts ended: its text, a font or its document changed"
    } else {
        return;
    };
    end(app);
    app.status(message);
    announce(ctx, crate::i18n::msg(message), Politeness::Polite);
}

/// The picture of one copy: its comparison's serial and its place in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PictureKey {
    serial: u64,
    copy: usize,
}

fn pictures(ctx: &egui::Context) -> Thumbnails<PictureKey> {
    let options = ThumbnailOptions::new().max_side(MAX_PICTURE);
    // Without lanes the pictures are drawn between frames, so a test's frames do not race worker threads.
    let options = if crate::under_test() { options.lanes(0) } else { options };
    Thumbnails::in_context(ctx, PICTURES, options)
}

/// Draws the pictures of a comparison's copies as the view turns and scales them.
struct Pictures<'a> {
    comparison: &'a FontComparison,
    /// The view's turn and scale, without its place.
    linear: Affine,
    cms: Arc<Cms>,
    trim: u64,
    /// The conversion into the monitor's profile the canvas draws through, and its key.
    display: Option<Arc<DisplayTransform>>,
    display_key: u64,
}

impl<'a> Pictures<'a> {
    fn new(comparison: &'a FontComparison, view: Affine) -> Self {
        let [a, b, c, d, ..] = view.as_coeffs();
        let profiles = &comparison.doc.color_profiles;
        Self {
            comparison,
            linear: Affine::new([a, b, c, d, 0.0, 0.0]),
            cms: vectorcraft_color::cms::for_document(profiles.rgb.as_deref(), profiles.cmyk.as_deref()),
            trim: trim_key(),
            display: None,
            display_key: 0,
        }
    }

    /// Converts the pictures as the canvas converts the art.
    fn shown_through(mut self, profile: &DisplayProfile, enabled: bool) -> Self {
        self.display = profile.transform(enabled);
        self.display_key = profile.key(enabled);
        self
    }

    /// The box of copy `i` as the view shows it, about the document's origin; `None` when it paints
    /// nothing.
    fn shown_box(&self, i: usize) -> Option<DocRect> {
        self.comparison
            .copies
            .get(i)?
            .bounds
            .filter(|b| b.width() > 0.0 && b.height() > 0.0)
            .map(|b| self.linear.transform_rect_bbox(b))
            .filter(|b| b.width() > 0.0 && b.height() > 0.0)
    }

    /// The size of copy `i` on the screen, in points.
    fn size(&self, i: usize) -> Vec2 {
        self.shown_box(i).map_or(Vec2::ZERO, |b| vec2(b.width() as f32, b.height() as f32))
    }
}

impl ThumbSource<PictureKey> for Pictures<'_> {
    /// A copy never changes: its picture does with the view, what pictures in the document's color settings show besides
    /// it ([`crate::panels::picture_key_of`]), the monitor's profile, stroke trimming and the text layout inputs.
    fn revision(&self, _: &PictureKey, _: &ThumbRequest) -> Revision {
        let view = self.linear.as_coeffs().map(f64::to_bits);
        let drawn = (crate::panels::picture_key_of(&self.cms), self.display_key);
        Revision::of(&(view, drawn, self.trim, vectorcraft_text::layout_inputs()))
    }

    fn render(&self, key: &PictureKey, request: &ThumbRequest) -> ThumbRender {
        let (Some(shown), Some(copy)) = (self.shown_box(key.copy), self.comparison.copies.get(key.copy)) else { return ThumbRender::Blank };
        let (side, linear, cms, trim) = (request.side, self.linear, self.cms.clone(), self.trim & 1 != 0);
        let (doc, node, display) = (self.comparison.doc.clone(), copy.node.clone(), self.display.clone());
        // The job shows pure black as the canvas does now.
        let opts = vectorcraft_render::RenderOptions::for_preview();
        let canceled = tl!("Canceled");
        let failed = tl!("The text could not be drawn in this font");
        #[cfg(test)]
        let fail_picture = self.comparison.fail_pictures;
        ThumbRender::Later(Box::new(move |cancel| {
            if cancel.is_cancelled() {
                return Err(LoadFailure::Message(canceled.to_owned()));
            }
            #[cfg(test)]
            if fail_picture {
                return Err(LoadFailure::Message(failed.to_owned()));
            }
            let _fonts = FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
            let draw = || draw_copy(&doc, &node, shown, linear, side, &opts);
            let picture = vectorcraft_color::cms::with_active(cms, || with_trim_inner_lobes(trim, draw));
            let mut picture = picture.ok_or_else(|| LoadFailure::Message(failed.to_owned()))?;
            let (width, paper) = (picture.width, paper(&node));
            let paper = Backdrop { everywhere: Some([paper.r(), paper.g(), paper.b()]), artboards: Vec::new(), grid: None };
            convert_over(display.as_deref(), bytemuck::cast_slice_mut(&mut picture.pixels), width, Affine::IDENTITY, Some((&paper, 1.0)));
            Ok(LoadedPicture::Image(super::color_image_owned(picture)))
        }))
    }
}

/// The picture of `node`, turned and scaled by `linear`, which puts it in `shown`: that box alone, with its
/// longest side `side` pixels, drawn with `opts`.
fn draw_copy(
    doc: &Document,
    node: &Arc<Node>,
    shown: DocRect,
    linear: Affine,
    side: u32,
    opts: &vectorcraft_render::RenderOptions,
) -> Option<vectorcraft_render::Rendered<Vec<u32>>> {
    thread_local! {
        static RENDERER: vectorcraft_render::KeptRenderer = vectorcraft_render::KeptRenderer::new();
    }
    let scale = f64::from(side) / shown.width().max(shown.height());
    // Rounded up, so that no ink at the far edge is cut off; the longest side can come out a hair over `side`.
    let pixels = |length: f64| (length * scale - 1e-6).ceil().clamp(1.0, f64::from(u16::MAX)) as u16;
    let view = Affine::scale(scale) * Affine::translate((-shown.x0, -shown.y0)) * linear;
    RENDERER.with(|r| r.borrow_mut().render_node_words_with(doc, node, pixels(shown.width()), pixels(shown.height()), view, opts))
}

/// Where the copies go, in screen points: `cells` in rows of equal columns, `gap` apart, to the right of
/// `original` where at least one fits before the right edge of `artboard`, else below `original`, from
/// its left edge or further left when that keeps the first column on the artboard. A row takes as many
/// columns as the artboard has room for, and at least one. Without an artboard they form one row.
fn place(original: Rect, artboard: Option<Rect>, cells: &[Vec2], gap: f32) -> Vec<Rect> {
    let cell = cells.iter().fold(Vec2::ZERO, |most, size| most.max(*size));
    let step = cell + Vec2::splat(gap);
    let columns_in = |width: f32| ((width + gap) / step.x).floor().max(0.0) as usize;
    let beside = pos2(original.right() + gap, original.top());
    let (start, columns) = match artboard {
        None => (beside, cells.len()),
        Some(board) => match columns_in(board.right() - beside.x) {
            0 => {
                let left = original.left().min(board.right() - cell.x).max(board.left());
                (pos2(left, original.bottom() + gap), columns_in(board.right() - left))
            }
            columns => (beside, columns),
        },
    };
    let columns = columns.max(1);
    let at = |i: usize| start + vec2((i % columns) as f32 * step.x, (i / columns) as f32 * step.y);
    cells.iter().enumerate().map(|(i, size)| Rect::from_min_size(at(i), *size)).collect()
}

/// The part of a copy's label that names the characters its font has no glyph for; `None` when it has
/// them all.
fn missing_note(missing: &[char]) -> Option<String> {
    if missing.is_empty() {
        return None;
    }
    let mut listed = missing.iter().take(LISTED).map(char::to_string).collect::<Vec<_>>().join(" ");
    if missing.len() > LISTED {
        listed.push_str(" …");
    }
    Some(crate::i18n::fmt(tl!("Not in this font: {characters}"), &[("characters", &listed)]))
}

/// The paper a copy is drawn on: white, or black when the text's first color is hard to see on white.
fn paper(node: &Node) -> Color32 {
    let color = match &node.kind {
        NodeKind::Text(t) => {
            let (_, above) = node.appearance.split_contents();
            let fill = above.iter().rev().find(|item| item.is_fill() && item.visible() && item.opacity() > 0.0 && !item.paint().is_none());
            fill.and_then(|item| item.paint().color()).or_else(|| {
                let style = &t.runs.first()?.style;
                style.fill.color().or_else(|| if style.has_stroke() { style.stroke.color() } else { None })
            })
        }
        _ => None,
    };
    let needs_dark_paper = color.is_some_and(|c| vectorcraft_color::wcag::contrast_ratio(c.to_rgb(), [1.0; 3]) < 3.0);
    if needs_dark_paper { Color32::BLACK } else { Color32::WHITE }
}

/// The look of a copy's card.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
#[non_exhaustive]
struct FontCopyStyle {
    #[style(metrics)]
    metrics: Metrics,
    #[style(focus)]
    focus: FocusLook,
    name: StyleColor,
    note: StyleColor,
    /// The edge of the card under the pointer.
    edge: StyleColor,
    pad: f32,
    gap: f32,
    radius: CornerRadius,
}

/// What a copy reports.
#[derive(Debug)]
struct FontCopyOutput {
    response: Response,
    /// Its font was chosen: a click, or Enter.
    kept: bool,
}

impl Outcome for FontCopyOutput {
    type Value = NoValue;

    fn response(&self) -> &Response {
        &self.response
    }
}

/// The text in one font on a card, with the font's name and any notes.
#[derive(craft::ui::contract::Component, craft::ui::contract::Props)]
#[component(canvas_control, content_painter)]
struct FontCopy<'a> {
    #[common]
    common: Common,
    name: &'a str,
    notes: [Option<&'a str>; 2],
    pictures: &'a Thumbnails<PictureKey>,
    picture: TextureState,
    /// The picture's size on the screen.
    size: Vec2,
    paper: Color32,
    kept: bool,
}

impl FontCopy<'_> {
    /// Whether the current picture is ready, or the copy paints nothing.
    fn drawn(&self) -> bool {
        matches!(self.picture, TextureState::Empty | TextureState::Ready(_))
    }

    fn lines(&self, style: &FontCopyStyle) -> impl Iterator<Item = TextRun<'_>> {
        let name = TextRun::new(self.name).role(TypeRole::Body).color(style.name);
        let color = style.note;
        std::iter::once(name).chain(self.notes.into_iter().flatten().map(move |note| TextRun::new(note).role(TypeRole::Caption).color(color)))
    }
}

impl Component for FontCopy<'_> {
    const ROLE: Role = Role::BUTTON;
    const PARTS: bool = false;
    const OVERLAYS: bool = false;
    /// Space stays the canvas's: held, it pans.
    const KEYS: KeyUse = KeyUse::of(Input::Pointer).with_activate(ActivateKeys::Enter);
    type Style = FontCopyStyle;
    type Output = FontCopyOutput;

    fn style(cx: &StyleCx<'_>, _: FontCopyStyleKey) -> FontCopyStyle {
        let tokens = cx.tokens;
        FontCopyStyle {
            metrics: Metrics::new(),
            focus: cx.focus_look(),
            name: cx.color(tokens.color.text.normal),
            note: cx.color(tokens.color.text.muted),
            edge: cx.color(tokens.color.accent.indicator),
            pad: tokens.space.pad.control,
            gap: tokens.space.gap.tight,
            radius: craft::ui::style::UiTokens::corner(tokens.shape.radius.control),
        }
    }

    /// Measures the picture and each line below it.
    fn measure(&mut self, cx: &MeasureCx<'_, Self>) -> Vec2 {
        let style = &cx.style;
        let mut size = self.size;
        for line in self.lines(style) {
            let line = cx.layout_at(&line, f32::INFINITY).size();
            size = vec2(size.x.max(line.x), size.y + style.gap + line.y);
        }
        size + Vec2::splat(2.0 * style.pad)
    }

    fn sense(&self) -> Sense {
        Sense::CLICK | Sense::FOCUS
    }

    fn update(&mut self, cx: &mut Cx<'_, Self>) {
        self.kept = self.drawn() && cx.activation().is_some();
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let (style, draw) = (&cx.style, ui.draw());
        draw.surface(cx.rect, SurfaceKind::Floating, Corners::All);
        let inner = cx.rect.shrink(style.pad);
        let picture = Rect::from_min_size(pos2(inner.center().x - self.size.x / 2.0, inner.top()), self.size);
        self.pictures.paint(&ui.content_painter(cx), picture, &self.picture, &ThumbPaint::default().paper(DataColor::new(self.paper)));
        let mut top = picture.bottom();
        for line in self.lines(style) {
            let line = draw.layout(&line, f32::INFINITY);
            top += style.gap;
            draw.galley(Pos2::new(inner.center().x - line.size().x / 2.0, top), &line);
            top += line.size().y;
        }
        if self.drawn() && cx.hit() && !cx.is_focused() {
            draw.stroke(&PaintShape::Rect(cx.rect, style.radius), StrokeWidth::Medium, style.edge);
        }
    }

    fn finish(self, cx: Cx<'_, Self>) -> FontCopyOutput {
        FontCopyOutput { response: cx.response.clone(), kept: self.kept }
    }
}

/// What the user did with the comparison in a pass.
enum Act {
    /// Keep the font of this copy.
    Keep(usize),
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PictureOutcome {
    Ready,
    Partial,
    Failed,
}

impl PictureOutcome {
    fn message(self) -> &'static str {
        match self {
            Self::Ready => tl!("Click a font or press Enter on it to keep it"),
            Self::Partial => tl!("Some font previews could not be drawn"),
            Self::Failed => tl!("The text could not be drawn in these fonts"),
        }
    }
}

/// The comparison over the canvas: the copies once the text is set in every font, and the bar over them.
/// Invalid comparisons are ended by [`pump`].
pub(super) fn show(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace) {
    if craft::ui::runtime::measure::active(ui.ctx()) || app.canvas.font_comparison.as_ref().is_none_or(|c| !c.holds(app)) {
        return;
    }
    let Some(st) = app.session.active() else { return };
    let Some(mut comparison) = app.canvas.font_comparison.take() else { return };
    let serial = comparison.serial;
    comparison.follow(&st.doc, app.session.prefs.missing_glyph_protection);
    let layout_changed = comparison.serial != serial;
    if layout_changed {
        pictures(ui.ctx()).retain(ui.ctx(), |key| key.serial == comparison.serial);
    }
    if !comparison.shown {
        comparison.opening_focus = ui.ctx().memory(|m| m.focused());
    }
    if !comparison.shown || layout_changed {
        announce(ui.ctx(), tl!("Compare Fonts. Setting the text in the selected fonts."), Politeness::Polite);
    }
    let set = !comparison.shown || comparison.set_next();
    comparison.shown = true;
    if !comparison.ready() {
        ui.ctx().request_repaint();
    }
    let (over, picked, message) = if comparison.ready() {
        let (over, picked, outcome) = copies(app, ui, space, &mut comparison);
        let message = if let Some(outcome) = outcome {
            let message = outcome.message();
            if comparison.announced_pictures != Some(outcome) {
                announce(ui.ctx(), message, Politeness::Polite);
                comparison.announced_pictures = Some(outcome);
            }
            message
        } else {
            // A new render can fail again even if its final message is the same.
            if comparison.announced_pictures == Some(PictureOutcome::Failed) {
                comparison.announced_pictures = None;
            }
            tl!("Drawing the font previews…")
        };
        (over, picked, message.to_owned())
    } else {
        let (n, total) = ((comparison.copies.len() + 1).to_string(), comparison.comparison.fonts.len().to_string());
        let message = crate::i18n::fmt(tl!("Setting the text in font {n} of {total}…"), &[("n", &n), ("total", &total)]);
        (original_box(&comparison, space), None, message)
    };
    // A press while the pictures are drawn again, the pass that starts it included, is the user's own
    // move of the focus.
    if comparison.focus_due && ui.input(|i| i.pointer.any_pressed()) {
        comparison.restore_focus = None;
    }
    let act = bar(app, ui, space, over, &message).then_some(Act::Cancel).or(picked);
    let font = match act {
        Some(Act::Keep(i)) => comparison.comparison.fonts.get(i).cloned(),
        _ => None,
    };
    let id = comparison.comparison.id;
    app.canvas.font_comparison = Some(comparison);
    if act.is_none() && set {
        return;
    }
    if !set {
        end(app);
        tell(app, "Compare Fonts ended because the text could not be set");
        return;
    }
    let Some(font) = font else {
        cancel(app);
        return;
    };
    end(app);
    match app.run("text.keepFont", font.keep_params(id)) {
        Ok(kept) => {
            let warnings: Vec<String> = crate::panels::primary_warnings(&kept).into_iter().map(str::to_owned).collect();
            if !warnings.is_empty() {
                tell_warnings(app, &warnings);
            }
        }
        Err(e) => tell(app, &e),
    }
}

/// The compared text's box on the screen.
fn original_box(comparison: &FontComparison, space: &CanvasSpace) -> Rect {
    let bounds = comparison.doc.node(comparison.comparison.id).and_then(|n| vectorcraft_render::painted_extent(&comparison.doc, n));
    bounds.map_or_else(|| Rect::from_center_size(space.view.rect.center(), Vec2::ZERO), |b| Rect::from_points(&space.view.quad(b)))
}

/// Shows and fits the cards, returning their bounds, the chosen copy, and the result once drawing settles.
fn copies(
    app: &mut VectorcraftApp,
    ui: &mut Ui,
    space: &CanvasSpace,
    comparison: &mut FontComparison,
) -> (Rect, Option<Act>, Option<PictureOutcome>) {
    let ctx = ui.ctx().clone();
    let original = original_box(comparison, space);
    let store = pictures(&ctx);
    let source = Pictures::new(comparison, space.view.affine()).shown_through(&app.display_profile, app.session.prefs.monitor_profile_display);
    let retried = InkRetry::new(&ctx, PICTURES, &source);
    let failure = tl!("The text could not be drawn in this font");
    let shown: Vec<(String, Option<String>, TextureState)> = comparison
        .comparison
        .fonts
        .iter()
        .zip(&comparison.copies)
        .enumerate()
        .map(|(i, (font, copy))| {
            let size = source.size(i);
            let request = ThumbRequest::exact(size.x.max(size.y), ctx.pixels_per_point());
            let key = PictureKey { serial: comparison.serial, copy: i };
            let picture = store.state(&ctx, &retried, &key, &request, Priority::VISIBLE);
            let failed = matches!(picture, TextureState::Failed { .. });
            let note = if failed { Some(failure.to_owned()) } else { missing_note(&copy.missing) };
            (font.name(), note, picture)
        })
        .collect();
    let mut cards: Vec<FontCopy<'_>> = shown
        .iter()
        .zip(&comparison.copies)
        .enumerate()
        .map(|(i, ((name, note, picture), copy))| {
            let paper = color32(source.display.as_deref(), paper(&copy.node));
            let (note, picture, size) = (note.as_deref(), picture.clone(), source.size(i));
            let empty = matches!(picture, TextureState::Empty).then(|| tl!("This frame shows no text in this font"));
            let notes = [empty, note];
            let card = FontCopy { common: Common::new(), name, notes, pictures: &store, picture, size, paper, kept: false };
            let ready = card.drawn();
            let mut description = match &card.picture {
                TextureState::Failed { .. } => String::new(),
                _ if ready => tl!("Keep this font").to_owned(),
                _ => tl!("The text is being drawn in this font").to_owned(),
            };
            for note in notes.into_iter().flatten() {
                if !description.is_empty() {
                    description.push_str(". ");
                }
                description.push_str(note);
            }
            card.id_salt(("font-copy", i)).label(name.clone()).description(description).enabled(ready)
        })
        .collect();
    let gap = Env::of(ui).tokens.space.gap.section;
    let sizes: Vec<Vec2> = cards.iter_mut().map(|card| card.measure_in(ui, Proposal::Ideal)).collect();
    let artboard = comparison.doc.artboard_at(space.view.to_doc(original.center())).and_then(|i| comparison.doc.artboards.get(i));
    let places = place(original, artboard.map(|a| Rect::from_points(&space.view.quad(a.rect))), &sizes, gap);
    let card_bounds = places.iter().copied().fold(Rect::NOTHING, Rect::union);
    let around = original.union(card_bounds);
    // The canvas holds egui's focus for the cards in it, so the focus runtime is asked which one has it.
    let mut on_card = false;
    let mut act = None;
    let mut first = None;
    let mut preferred = None;
    let mut loading = false;
    let mut failed = false;
    for (i, (card, rect)) in cards.into_iter().zip(places).enumerate() {
        let ready = card.drawn();
        loading |= matches!(card.picture, TextureState::Missing | TextureState::Loading { .. });
        failed |= matches!(card.picture, TextureState::Failed { .. });
        if !ready {
            // The disabled card's background still takes presses.
            pointer::hold_ground(ui, ui.scope_id().with(("font-copy-ground", i)), rect);
        }
        let out = card.show_at(ui, rect);
        let id = out.response.id;
        if focus::has(&ctx, id) {
            on_card = true;
            comparison.restore_focus = Some(id);
        }
        if ready {
            first.get_or_insert(id);
            if comparison.restore_focus == Some(id) {
                preferred = Some(id);
            }
        }
        if out.kept {
            act = Some(Act::Keep(i));
        }
    }
    // A card that is disabled or gone while it is drawn again hands its focus to the canvas; any other
    // move of the focus is the user's.
    if !on_card && focus::has_any(&ctx) && !(comparison.focus_due && focus::document_focused(&ctx)) {
        comparison.restore_focus = None;
        preferred = None;
    }
    comparison.focus_due |= loading;
    let outcome = (!loading).then_some(match (first, failed) {
        (None, _) => PictureOutcome::Failed,
        (Some(_), true) => PictureOutcome::Partial,
        (Some(_), false) => PictureOutcome::Ready,
    });
    if comparison.fits_left > 0 {
        let area = super::bar_area(app, ui, space.view.rect);
        let overflow = (area.left() - card_bounds.left()).max(0.0)
            + (area.top() - card_bounds.top()).max(0.0)
            + (card_bounds.right() - area.right()).max(0.0)
            + (card_bounds.bottom() - area.bottom()).max(0.0);
        let navigating = space.wheel().is_some() || ui.input(|i| i.pointer.is_decidedly_dragging());
        if area.is_positive() && act.is_none() && !navigating && overflow > 0.0 && overflow < comparison.last_overflow {
            comparison.fits_left -= 1;
            comparison.last_overflow = overflow;
            // Queue a jump so the next layout measures the cards at the fitted zoom.
            app.request_view(ViewRequest::Place(ViewCommands::FitLayers), Some(document_box(space, around)));
            ctx.request_repaint();
            return (around, act, outcome);
        } else {
            comparison.fits_left = 0;
        }
    }
    if !loading {
        settle_focus(ui, comparison, preferred.or(first));
    }
    (around, act, outcome)
}

/// Gives `card` the focus once the pictures are ready: at the start, and again when a card had it before
/// they were redrawn. A control the user moved to meanwhile keeps it.
fn settle_focus(ui: &Ui, comparison: &mut FontComparison, card: Option<Id>) {
    let ctx = ui.ctx();
    let current = ctx.memory(|m| m.focused());
    if !comparison.focus_due {
        if current.is_none() {
            comparison.restore_focus = None;
        }
        return;
    }
    // Let the focus runtime process a press elsewhere before requesting focus.
    if ui.input(|i| i.pointer.any_pressed()) {
        ctx.request_repaint();
        return;
    }
    let opening = if comparison.focused { None } else { comparison.opening_focus };
    let wanted = card.filter(|_| !comparison.focused || comparison.restore_focus.is_some());
    let handed_back = comparison.restore_focus.is_some() && focus::document_focused(ctx);
    if current.is_some() && current != opening && !handed_back {
        comparison.focused = true;
    } else if let Some(card) = wanted {
        if !focus::request(ctx, FocusTarget::Id(card)) {
            return;
        }
        comparison.focused = true;
        comparison.restore_focus = Some(card);
    }
    comparison.focus_due = false;
}

/// The document's box around screen rectangle `r`.
fn document_box(space: &CanvasSpace, r: Rect) -> DocRect {
    let [a, b, c, d] = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].map(|p| space.view.to_doc(p));
    DocRect::from_points(a, c).union(DocRect::from_points(b, d))
}

/// The bar over (or under) `around`, which says what to do and holds Cancel. True when Cancel was pressed.
fn bar(app: &VectorcraftApp, ui: &mut Ui, space: &CanvasSpace, around: Rect, message: &str) -> bool {
    let area = super::bar_area(app, ui, space.view.rect);
    // A canvas this small has no room for the bar.
    if !area.is_positive() {
        return false;
    }
    let hung = around.expand2(vec2(0.0, Env::of(ui).tokens.space.gap.section));
    let mut cancel = false;
    let _ = Popover::new(tl!("Compare Fonts"), Bind::given(true))
        .content_surface()
        .overlay(|_| {
            Overlay::floating().modeless().bounds(area).place(Place::anchored(Anchor::Rect(hung), Side::Above, Align::Center).flipping_across())
        })
        .dismiss(Dismiss::new().outside(Outside::Keep))
        .escape(false)
        .show(ui, |ui, _| {
            let _ = Bar::new(tl!("Compare Fonts"), BarKind::Tool).surface(SurfaceKind::Floating).show(ui, |ui, _| {
                let _ = Text::new(message.to_owned()).show(ui);
                cancel |= Button::new(tl!("Cancel")).show(ui).clicked();
            });
        });
    cancel
}

#[cfg(test)]
mod tests;
