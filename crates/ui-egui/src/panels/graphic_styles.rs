//! Graphic Styles panel: the document's styles as rendered thumbnails (Thumbnail View) or rows
//! (Small and Large List View), shown on a square or on type; a style with no fill and no stroke
//! shows the shape outlined in black and filled with white, under a red slash.
//!
//! The panel is a [`PresetBrowser`] over the styles. A click applies a style to the selection (Alt
//! adds it on top); Shift and Cmd/Ctrl select several. The style last selected is the one the
//! Symbol Styler and the Symbol Sprayer's User Defined Style apply. Double-click opens Graphic Style
//! Options. F2 and the context menu's Rename… rename a style: in its row in the list views, and in
//! Graphic Style Options in Thumbnail View, whose tiles show no names. A style dragged moves in the
//! list; dropped on another with Alt held it replaces that style's look, on New Graphic Style it is
//! duplicated, on Delete Graphic Style it is deleted as the button deletes. Art or an appearance
//! dropped on the panel becomes a new style, and dropped on a style with Alt held replaces that
//! style with its look (`graphicStyle.redefine`). The Control bar's Style link and chip open the
//! same panel in one popover ([`style_control`]). Graphic style libraries open in library panels
//! ([`GraphicStyleLibraries`]).

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use craft::behavior::overlay::{Align, Side};
use craft::behavior::{EditEvent, GesturePhase, IconId, Selection};
use craft::ui::buttons::{Button, ButtonFrame, ButtonOutput};
use craft::ui::contract::overlay::{Anchor, Place};
use craft::ui::contract::{
    Bind, DropAt, DropPayload, DropPlace, Entry, ListDrag, MemoProps, PopupKind, Props as _, ReorderMove, SelectMode, Show as _, ShowContainer as _,
    Trigger, lead_position,
};
use craft::ui::display::{Divider, Picture, PictureSize, Text};
use craft::ui::list::ThumbAspect;
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::patterns::presets::{
    PresetBrowser, PresetDrop, PresetEvent, PresetFns, PresetReorder, PresetRow, PresetRowMenu, PresetSource, PresetState, PresetView,
};
use craft::ui::popover::Popover;
use craft::ui::primitives::{
    ContentPainterCx, IconSpec, PaintShape, Priority, Revision, ThumbPaint, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails,
};
use craft::ui::runtime::commands::{CommandRef, CommandState, CommandStates};
use craft::ui::runtime::env::Env;
use craft::ui::runtime::keys::{self, Intent};
use craft::ui::runtime::measure;
use craft::ui::sections::{FooterAction, FooterBar, FooterOutput, Panel};
use craft::ui::style::DataColor;
use craft_geom::{Affine, Point, shapes};
use egui::{Color32, Rect, TextureHandle, Ui, pos2, vec2};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint, Swatch};
use vectorcraft_doc::inks::swatch_ink;
use vectorcraft_doc::style_libs::STYLE_LIBRARIES;
use vectorcraft_doc::text::{CharStyle, TextObject};
use vectorcraft_doc::{
    Appearance, AppearanceItem, ColorMode, DEFAULT_GRAPHIC_STYLE, Document, FillLayer, GraphicStyle, Node, NodeId, NodeKind, PatternDef, StrokeLayer,
    StyleLibrary,
};
use vectorcraft_engine::cmd::swatchlib::LibraryInfo;
use vectorcraft_engine::cmd::{styled_node, stylelib};

use super::library_panel::{self, LibraryKey, LibraryKind, LibraryRef, Row};
use super::{alt_held, popup_view, selection_len};
use crate::VectorcraftApp;
use crate::menus::{Sep, c, cp, sub};
use crate::panel_drag::PanelDrag;

/// A style of the panel: its name, which is unique in a document.
pub(crate) type StyleKey = String;

/// A document's graphic style dragged out to the canvas. `reverts` identifies the contents it came from.
#[derive(Clone, Debug)]
pub(crate) struct StyleDrag {
    pub(crate) document: u64,
    pub(crate) reverts: u64,
    pub(crate) name: StyleKey,
}

/// The panel's views (`ui.panelView {panel: "graphicStyles", view}`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum View {
    #[default]
    Thumbnail,
    SmallList,
    LargeList,
}

impl View {
    const ALL: [(View, &'static str); 3] =
        [(View::Thumbnail, "Thumbnail View"), (View::SmallList, "Small List View"), (View::LargeList, "Large List View")];

    /// The browser's view for this one.
    fn preset_view(self) -> PresetView {
        match self {
            View::Thumbnail => PresetView::Grid,
            View::SmallList | View::LargeList => PresetView::List,
        }
    }

    /// Whether a style is renamed in a field over its name. Thumbnail View shows no names, and a field there would be
    /// as narrow as the tile, so its renames open Graphic Style Options.
    fn renames_in_place(self) -> bool {
        self.preset_view() == PresetView::List
    }

    /// The thumbnail zoom of this view: the grid's tiles about 40 points, as production's, and the list rows small or
    /// large.
    fn zoom(self) -> f64 {
        match self {
            View::Thumbnail => 5.0 / 6.0,
            View::SmallList => 0.5,
            View::LargeList => 2.0,
        }
    }
}

/// What the thumbnails show the styles on (Use Square / Use Text for Previews).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, MemoProps)]
pub(crate) enum Preview {
    #[default]
    Square,
    Text,
}

/// How the thumbnails show a style: on the square or on type, and whether type's characters take the style's colours
/// (the preference Override Character Color).
#[derive(Clone, Copy, PartialEq, MemoProps)]
pub(crate) struct ThumbLook {
    preview: Preview,
    override_chars: bool,
}

impl ThumbLook {
    fn of(app: &VectorcraftApp, preview: Preview) -> Self {
        ThumbLook { preview, override_chars: app.session.prefs.override_char_color }
    }
}

/// [`look_hashes`] of a document and the `(uid, revision, color context)` they were computed at.
type Looks = ((u64, u64, u64), Arc<Vec<u64>>);

/// The Graphic Styles panel's state for the session (`UiState::graphic_styles_panel`).
#[derive(Clone, Debug, Default)]
pub(crate) struct GraphicStylesPanel {
    /// The browser's view settings.
    state: PresetState<StyleKey>,
    /// The styles selected in the panel; the lead is the one the Symbol Styler applies.
    selection: Selection<StyleKey>,
    /// What the thumbnails show the styles on.
    preview: Preview,
    /// [`look_hashes`] of the active document and the `(uid, revision)` they were computed at.
    looks: Option<Looks>,
}

/// The panel's settings in the pop-up of the Control bar's Style link ([`popup_view`]): its view, search text and what
/// the thumbnails show the styles on. The selection is the panel's, which the commands act on.
#[derive(Clone, Debug, Default)]
pub(crate) struct PopupView {
    view: View,
    state: PresetState<StyleKey>,
    preview: Preview,
}

impl PopupView {
    /// Exchanges the settings with the panel's, its `view` and those of `panel`.
    pub(crate) fn exchange(&mut self, view: &mut View, panel: &mut GraphicStylesPanel) {
        std::mem::swap(&mut self.view, view);
        std::mem::swap(&mut self.state, &mut panel.state);
        std::mem::swap(&mut self.preview, &mut panel.preview);
    }
}

const STYLE_THUMBS: &str = "vc-style-thumbs";
const POPUP_STYLE_THUMBS: &str = "vc-style-popup-thumbs";

/// Thumbnail caches separate styles from libraries that use the same name, and the independently configured popup.
fn thumbnails(ctx: &egui::Context, salt: &'static str) -> Thumbnails<StyleKey> {
    Thumbnails::in_context(ctx, salt, ThumbnailOptions::new())
}

thread_local! {
    // PLAN: the sheet drops RENDERER, but `render` and `render_object` need one renderer that outlives a call.
    static RENDERER: RefCell<vectorcraft_render::Renderer> = RefCell::new(vectorcraft_render::Renderer::new());
}

// ---------- thumbnails ----------

/// Does `g` stroke with a brush?
fn uses_brush(g: &GraphicStyle) -> bool {
    g.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()))
}

/// Does `g` have no fill and no stroke? A fill or stroke row whose paint is None does not count; a
/// hidden row or one with zero opacity does. The thumbnails of such a style show the preview shape
/// with a black outline, a white fill and a red slash ([`backing`], [`slash`]).
fn paints_nothing(g: &GraphicStyle) -> bool {
    g.appearance.items.iter().all(|i| i.paint().is_none())
}

/// `g` with a white fill below its rows and a black stroke `width` wide above them, and every row
/// above the contents, so the white fill also covers type's own character colors: the shape a
/// style with no fill and no stroke is shown on, with the style's effects and transparency.
fn backing(g: &GraphicStyle, width: f64) -> GraphicStyle {
    let mut g = g.clone();
    g.appearance.contents_index = None;
    g.appearance.items.insert(0, AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::WHITE))));
    g.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), width)));
    g
}

/// The red of the slash on the thumbnail of a style with no fill and no stroke.
const SLASH: [f32; 3] = [230.0, 0.0, 0.0];

/// Draw a red slash (`/`) across the middle of `img`, a third of its side long, over what is there.
fn slash(img: &mut egui::ColorImage) {
    let [w, h] = img.size;
    let side = w.min(h) as f32;
    let (cx, cy, half) = (w as f32 / 2.0, h as f32 / 2.0, side / 6.0);
    let (a, b) = (pos2(cx - half, cy + half), pos2(cx + half, cy - half));
    let radius = (side * 0.035).max(0.9);
    let ab = b - a;
    for y in 0..h {
        for x in 0..w {
            let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
            let t = ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0);
            let cover = (radius + 0.5 - (p - (a + ab * t)).length()).clamp(0.0, 1.0);
            if cover > 0.0
                && let Some(px) = img.pixels.get_mut(y * w + x)
            {
                let mix = |old: u8, new: f32| (old as f32 + (new - old as f32) * cover).round() as u8;
                *px = Color32::from_rgb(mix(px.r(), SLASH[0]), mix(px.g(), SLASH[1]), mix(px.b(), SLASH[2]));
            }
        }
    }
}

/// Can `g` show a gradient between two spot inks: one of its own, or one in the art of a pattern or
/// brush it paints with?
fn may_mix_inks(g: &GraphicStyle) -> bool {
    uses_brush(g)
        || g.appearance.items.iter().any(|i| match i.paint() {
            Paint::Gradient(g) => g.gradient.links_two_inks(),
            Paint::Pattern { .. } => true,
            _ => false,
        })
}

/// What a style's thumbnail paints with besides the style: the patterns, brushes, spot inks and
/// color mode of a document, or the patterns and brushes of a library (in RGB).
#[derive(Clone, Copy)]
struct Paints<'a> {
    patterns: &'a [PatternDef],
    /// The stored brush library; `None` draws with the brushes a new document has.
    brushes: Option<&'a [Value]>,
    /// The document whose spot inks gradients print over each other; `None` for a library, which
    /// stores its styles' paints without swatch links.
    inks: Option<&'a Document>,
    mode: ColorMode,
}

impl<'a> Paints<'a> {
    fn of(d: &'a Document) -> Self {
        let brushes = d.unknown.get("brushes").map(|v| v.as_array().map_or(&[][..], Vec::as_slice));
        Self { patterns: &d.patterns, brushes, inks: Some(d), mode: d.color_mode }
    }

    /// The patterns and brushes of a library. An empty brush list uses no brushes.
    fn library(lib: &'a StyleLibrary) -> Self {
        Self { patterns: &lib.patterns, brushes: Some(&lib.brushes), inks: None, mode: ColorMode::Rgb }
    }

    /// The document's spot inks: of each name, the first swatch, when that is one ([`swatch_ink`]).
    fn spot_inks(self) -> impl Iterator<Item = &'a Swatch> {
        let mut seen = HashSet::new();
        let swatches = self.inks.into_iter().flat_map(Document::swatches_iter);
        swatches.filter(move |w| seen.insert(w.name.as_str()) && swatch_ink(w).is_some())
    }

    /// Hash the document's spot inks and its Spot Colors option once for `styles`, which share them.
    /// 0 when none of `styles` can mix two inks, since [`look_hash`] then reads no hash.
    fn ink_hash(self, styles: &[GraphicStyle]) -> u64 {
        if !styles.iter().any(may_mix_inks) {
            return 0;
        }
        let mut h = DefaultHasher::new();
        self.inks.map(|d| d.spot_use_lab).hash(&mut h);
        serde_json::to_vec(&self.spot_inks().collect::<Vec<_>>()).unwrap_or_default().hash(&mut h);
        h.finish()
    }

    /// Does `g` draw with a brush: a brushed stroke of its own, or one in the tile art of a pattern
    /// it paints with?
    fn draws_with_brush(self, g: &GraphicStyle) -> bool {
        uses_brush(g) || !g.brushes_with_tiles(self.patterns).is_empty()
    }

    /// Hash the stored brush list once for `styles`, which share it. `None` marks the default
    /// brushes. 0 when none of `styles` draws with a brush ([`Self::draws_with_brush`]), since
    /// [`look_hash`] then reads no hash.
    fn brush_hash(self, styles: &[GraphicStyle]) -> u64 {
        if !styles.iter().any(|g| self.draws_with_brush(g)) {
            return 0;
        }
        let mut h = DefaultHasher::new();
        self.brushes.map(|brushes| serde_json::to_vec(brushes).unwrap_or_default()).hash(&mut h);
        h.finish()
    }
}

/// Hash the appearance, transparency, referenced patterns, color mode, and active color settings
/// and profiles of `g`. For a style that draws with a brush ([`Paints::draws_with_brush`]), include
/// the hash of the entire brush list that [`render`] makes available to pattern tiles and brush
/// artwork. For a style that can mix two spot inks ([`may_mix_inks`]), include the hash of the
/// document's inks.
fn look_hash(paints: Paints, brush_hash: u64, ink_hash: u64, g: &GraphicStyle) -> u64 {
    let mut h = DefaultHasher::new();
    super::color_key().hash(&mut h);
    serde_json::to_vec(&(&g.appearance, g.opacity, g.blend, g.isolate, g.knockout, paints.mode)).unwrap_or_default().hash(&mut h);
    for it in &g.appearance.items {
        if let Paint::Pattern { pattern, .. } = it.paint()
            && let Some(p) = paints.patterns.iter().find(|p| p.name == *pattern)
        {
            serde_json::to_vec(p).unwrap_or_default().hash(&mut h);
        }
    }
    if paints.draws_with_brush(g) {
        brush_hash.hash(&mut h);
    }
    if may_mix_inks(g) {
        ink_hash.hash(&mut h);
    }
    h.finish()
}

/// [`look_hash`] of every style of the active document, computed once per revision and color context.
fn look_hashes(panel: &mut GraphicStylesPanel, app: &VectorcraftApp) -> Arc<Vec<u64>> {
    let Some(st) = app.session.active() else { return Arc::default() };
    let key = (st.uid, st.revision, super::color_key());
    match &panel.looks {
        Some((k, looks)) if *k == key => looks.clone(),
        _ => {
            let paints = Paints::of(&st.doc);
            let styles = &st.doc.graphic_styles;
            let (brush_hash, ink_hash) = (paints.brush_hash(styles), paints.ink_hash(styles));
            let looks: Arc<Vec<u64>> = Arc::new(styles.iter().map(|g| look_hash(paints, brush_hash, ink_hash, g)).collect());
            panel.looks = Some((key, looks.clone()));
            looks
        }
    }
}

/// Style `g` applied (as `graphicStyle.apply` applies it) to the preview shape, rendered `px`
/// pixels square on white, with `paints`. A style with no fill and no stroke ([`paints_nothing`])
/// is shown on the shape outlined in black and filled with white, under a red slash.
fn render(paints: Paints, g: &GraphicStyle, look: ThumbLook, px: u32) -> Option<egui::ColorImage> {
    const SIDE: f64 = 100.0;
    let empty = paints_nothing(g);
    let backed;
    let g = if empty {
        // An outline 1.5 pixels wide on images up to 150 pixels across, and one hundredth of the
        // image width on larger ones.
        backed = backing(g, (1.5 * SIDE / px.max(1) as f64).max(1.0));
        &backed
    } else {
        g
    };
    // In the document's color mode, so the style shows its colors as the document's art does.
    let mut doc = Document::new_with_mode(SIDE, SIDE, paints.mode);
    doc.patterns = paints.patterns.to_vec();
    if paints.draws_with_brush(g)
        && let Some(b) = paints.brushes
    {
        doc.unknown.insert("brushes".into(), Value::Array(b.to_vec()));
    }
    // The spot inks and the Spot Colors option decide how a gradient between two inks shows.
    if may_mix_inks(g)
        && let Some(d) = paints.inks
    {
        *doc.swatches = paints.spot_inks().cloned().collect();
        doc.spot_use_lab = d.spot_use_lab;
    }
    let id = doc.alloc_id();
    let shape = match look.preview {
        Preview::Square => Node::path(id, shapes::rectangle(craft_geom::Rect::new(22.0, 22.0, 78.0, 78.0)), Appearance::default()),
        Preview::Text => {
            let style = CharStyle { size: 54.0, ..Default::default() };
            let mut n = Node::new(id, NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "Aa", style))));
            if let Some(b) = n.geometric_bounds() {
                n.transform(Affine::translate(Point::new(SIDE / 2.0, SIDE / 2.0) - b.center()), false);
            }
            n
        }
    };
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, styled_node(&shape, g, look.override_chars)).ok()?;
    let img = RENDERER.with(|r| r.borrow_mut().render_region_words(&doc, craft_geom::Rect::new(0.0, 0.0, SIDE, SIDE), px as f64 / SIDE, true));
    let mut img = crate::canvas::color_image_owned(img);
    if empty {
        slash(&mut img);
    }
    Some(img)
}

/// The version of the picture of a style with look hash `hash` shown as `look`: Override Character
/// Color changes only how type takes a style, and stroke trimming changes how strokes draw.
fn thumb_revision(hash: u64, look: ThumbLook) -> Revision {
    let trim = vectorcraft_render::effects::stroke::trim_generation();
    Revision::of(&(hash, look.preview, look.preview == Preview::Text && look.override_chars, trim))
}

/// The styles of a document version as the panel's presets and their thumbnails: the framework asks for a picture
/// per style and revision.
#[derive(Clone, Copy, MemoProps)]
pub(crate) struct StyleThumbs<'a> {
    uid: u64,
    revision: u64,
    #[memo_props(covered_by = "revision", reason = "a document version's styles are fixed")]
    d: &'a Document,
    #[memo_props(covered_by = "revision", reason = "worked out once from the document version")]
    looks: &'a [u64],
    look: ThumbLook,
    store: &'static str,
}

impl ThumbSource<StyleKey> for StyleThumbs<'_> {
    fn revision(&self, key: &StyleKey, _: &ThumbRequest) -> Revision {
        let look = self.d.graphic_style_index(key).map(|i| {
            self.looks.get(i).copied().unwrap_or_else(|| {
                let g = &self.d.graphic_styles[i];
                let (paints, one) = (Paints::of(self.d), std::slice::from_ref(g));
                look_hash(paints, paints.brush_hash(one), paints.ink_hash(one), g)
            })
        });
        thumb_revision(look.unwrap_or_default(), self.look)
    }

    fn render(&self, key: &StyleKey, request: &ThumbRequest) -> ThumbRender {
        let Some(g) = self.d.graphic_style(key) else { return ThumbRender::Blank };
        render(Paints::of(self.d), g, self.look, request.side).map_or(ThumbRender::Blank, ThumbRender::Ready)
    }
}

/// The styles of a library as thumbnails.
struct LibThumbs<'a> {
    style: &'a LibStyle,
    look: ThumbLook,
}

impl ThumbSource<StyleKey> for LibThumbs<'_> {
    fn revision(&self, _: &StyleKey, _: &ThumbRequest) -> Revision {
        thumb_revision(self.style.look, self.look)
    }

    fn render(&self, _: &StyleKey, request: &ThumbRequest) -> ThumbRender {
        let paints = Paints::library(&self.style.lib);
        render(paints, self.style.style(), self.look, request.side).map_or(ThumbRender::Blank, ThumbRender::Ready)
    }
}

#[cfg(test)]
pub(super) fn library_thumbnail(app: &VectorcraftApp, style: &LibStyle) -> ThumbRender {
    let source = LibThumbs { style, look: ThumbLook::of(app, Preview::Square) };
    source.render(&style.style().name, &ThumbRequest::for_cell(100.0, 1.0))
}

/// Paint `key`'s thumbnail of `source`, kept in the cache named `store` ([`thumbnails`]), into `rect`; white until the
/// picture is there.
fn paint_thumb(cx: &ContentPainterCx<'_>, rect: Rect, store: &'static str, source: &dyn ThumbSource<StyleKey>, key: &StyleKey) {
    let ctx = cx.painter.ctx().clone();
    let thumbs = thumbnails(&ctx, store);
    let request = ThumbRequest::for_cell(rect.width().max(rect.height()), ctx.pixels_per_point());
    let state = thumbs.state(&ctx, &crate::ink_retry::InkRetry::new(&ctx, store, source), key, &request, Priority::VISIBLE);
    if !thumbs.paint(cx, rect, &state, &ThumbPaint::default().checker(false)) {
        cx.with_draw(|draw| draw.data_fill(&PaintShape::Rect(rect, egui::CornerRadius::ZERO), DataColor::new(Color32::WHITE)));
    }
}

/// Style `g` on a copy of the first selected object (else on the preview shape), `px` pixels square
/// on white; a style with no fill and no stroke shows the object outlined in black and filled with
/// white, under a red slash, as [`render`] shows it. One texture, made again only when the
/// document, the style's look, the size or stroke trimming changes, or it lacks a CMYK image for
/// want of memory ([`crate::ink_retry`]).
fn object_preview(app: &VectorcraftApp, ctx: &egui::Context, g: &GraphicStyle, look: u64, preview: Preview, px: u32) -> Option<TextureHandle> {
    let st = app.session.active()?;
    let slot = egui::Id::unique("gs-large");
    let trim = vectorcraft_render::effects::stroke::trim_generation();
    let selected = st.selection.objects.first().copied();
    let shown = (st.uid, st.revision, selected, look, px, preview, app.session.prefs.override_char_color, trim);
    let kept = crate::ink_retry::KeptPicture::new(ctx, "gs-large", shown);
    let key = egui::Id::unique((shown, kept.tries()));
    if let Some((k, tex)) = ctx.data(|d| d.get_temp::<(egui::Id, TextureHandle)>(slot))
        && k == key
    {
        return Some(tex);
    }
    let image = kept.draw(|| match selected.and_then(|id| st.doc.node(id)) {
        Some(n) => render_object(app, &st.doc, n, g, px),
        None => render(Paints::of(&st.doc), g, ThumbLook::of(app, preview), px),
    })?;
    let tex = ctx.load_texture("gs-large", image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(slot, (key, tex.clone())));
    Some(tex)
}

/// Style `g` on a copy of `n` (an object of `doc`), rendered `px` pixels square on white: the image
/// of [`object_preview`].
fn render_object(app: &VectorcraftApp, doc: &Document, n: &Node, g: &GraphicStyle, px: u32) -> Option<egui::ColorImage> {
    let empty = paints_nothing(g);
    let styled = if empty {
        // An outline about 1.5 pixels wide on the object scaled to the preview.
        let side = n.geometric_bounds().map_or(1.0, |b| b.width().max(b.height()));
        styled_node(n, &backing(g, (1.5 * side / px.max(1) as f64).max(1e-3)), app.session.prefs.override_char_color)
    } else {
        styled_node(n, g, app.session.prefs.override_char_color)
    };
    let img = RENDERER.with(|r| r.borrow_mut().render_node_thumbnail_words(doc, &styled, px, Some([255; 4])))?;
    let mut img = crate::canvas::color_image_owned(img);
    if empty {
        slash(&mut img);
    }
    Some(img)
}

/// The tip over a style: it large, on the selected object when there is one, with its name.
fn large_tip(app: &VectorcraftApp, thumbs: &StyleThumbs, ui: &mut Ui, key: &StyleKey) {
    let Some(i) = thumbs.d.graphic_style_index(key) else { return };
    // The preview is a card thumbnail (`size.thumb.card`) wide, and as tall: the tip is that wide, and the square
    // picture fills it.
    let side = Env::of(ui).tokens.size.thumb.card;
    let px = (side * ui.ctx().pixels_per_point()).round() as u32;
    let look = thumbs.looks.get(i).copied().unwrap_or_default();
    let tex = object_preview(app, ui.ctx(), &thumbs.d.graphic_styles[i], look, thumbs.look.preview, px);
    ui.set_max_width(side);
    let texture = tex.as_ref().map(TextureHandle::id);
    // Decorative: the style's name below it says what it shows.
    Picture::painter("", ThumbAspect::SQUARE, move |cx, rect| {
        cx.with_draw(|draw| match texture {
            Some(id) => draw.texture(rect, id, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))),
            None => draw.data_fill(&PaintShape::Rect(rect, egui::CornerRadius::ZERO), DataColor::new(Color32::WHITE)),
        })
    })
    .extent(PictureSize::Fill)
    .show(ui);
    Text::new(key.clone()).show(ui);
}

// ---------- the panel ----------

/// The panel's presets: one per style, in document order, with their thumbnails. The Default Graphic Style is neither
/// renamed nor deleted, and `in_place` says whether the others are renamed in the list ([`View::renames_in_place`]).
fn style_source(thumbs: StyleThumbs<'_>, in_place: bool) -> PresetSource<'_, StyleKey> {
    let fns = PresetFns::new(|t: &StyleThumbs, _| t.d.graphic_styles.iter().map(|g| PresetRow::item(g.name.clone(), g.name.clone(), 0)).collect())
        .can_delete(|t, key| key != DEFAULT_GRAPHIC_STYLE && t.d.graphic_style_index(key).is_some())
        .thumb(|t, cx, rect, info| paint_thumb(cx, rect, t.store, t, info.key));
    let fns = if in_place { fns.can_rename(|_, key| key != DEFAULT_GRAPHIC_STYLE) } else { fns.can_rename(|_, _| false) };
    PresetSource::new(thumbs, fns)
}

/// Whether the rename key (F2) reached the browser's list `list` in this pass and no name there took it. The key is
/// taken here, so it renames once.
fn rename_key(ctx: &egui::Context, list: egui::Id) -> bool {
    if measure::active(ctx) {
        return false;
    }
    let mut intents = keys::intents_of(ctx, Some(list), false);
    let pressed = intents.take(Intent::Rename);
    if pressed {
        keys::settle(ctx, Some(list), &intents);
    }
    pressed
}

/// The thumbnails of the active document's styles: its document `doc`, their [`look_hash`]es `looks`, shown on
/// `preview`.
fn style_thumbs<'a>(app: &VectorcraftApp, doc: &'a Document, looks: &'a [u64], preview: Preview, store: &'static str) -> StyleThumbs<'a> {
    let (uid, revision) = app.session.active().map_or((0, 0), |st| (st.uid, st.revision));
    StyleThumbs { uid, revision, d: doc, looks, look: ThumbLook::of(app, preview), store }
}

/// The styles selected in the panel (those still in the document), in panel order.
fn selected(app: &VectorcraftApp) -> Vec<String> {
    let Some(st) = app.session.active() else { return Vec::new() };
    st.doc.graphic_styles.iter().filter(|g| app.ui.graphic_styles_panel.selection.contains(&g.name)).map(|g| g.name.clone()).collect()
}

/// Select `names` in the panel; the last is the lead, which the symbolism tools take
/// ([`follow_symbolism_style`]).
fn select(app: &mut VectorcraftApp, names: Vec<String>) {
    let lead = names.last().cloned();
    let before = std::mem::replace(&mut app.ui.graphic_styles_panel.selection, Selection::new(names, lead.clone(), lead));
    follow_symbolism_style(app, &before);
}

/// The styles a command on `key` acts on: the selection when `key` is one of them, else `key` alone.
fn targets(app: &VectorcraftApp, key: &str) -> Vec<String> {
    let sel = selected(app);
    if sel.iter().any(|s| s == key) { sel } else { vec![key.to_string()] }
}

/// The styles of `names` that Delete removes: all of them, the Default Graphic Style too when other styles go with
/// it, as production's Delete button and panel menu did; none when the Default is the only one.
fn doomed(names: &[String]) -> Vec<String> {
    if names.iter().all(|n| n == DEFAULT_GRAPHIC_STYLE) { Vec::new() } else { names.to_vec() }
}

/// The footer's actions, by their index in the order [`panel_body`] gives them: the first [`AT_START`] sit at the start
/// edge (Library, Break Link), then Delete at the end edge with New before it.
const AT_LIBRARY: usize = 0;
const AT_BREAK_LINK: usize = 1;
const AT_DELETE: usize = 2;
const AT_NEW: usize = 3;
const AT_START: usize = 2;

/// The Graphic Styles panel, in the room its dock or window gives it.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    panel_body(app, ui, STYLE_THUMBS, 0);
}

/// The thumbnails a row of the grid holds in the Control bar's popover, which takes its width from its content.
const POPOVER_COLUMNS: u16 = 6;

/// The panel's contents. `columns` is the grid's width in thumbnails where the panel takes its width from its content
/// (a popover); 0 where it is given its width.
fn panel_body(app: &mut VectorcraftApp, ui: &mut Ui, store: &'static str, columns: u16) {
    // The document is shared (an `Arc`): holding it while drawing copies nothing.
    let Some((uid, reverts, doc)) = app.session.active().map(|d| (d.uid, d.reverts, d.doc.clone())) else {
        super::empty_state(ui, "dc-graphic-styles", tl!("No document"), tl!("Open a document to see its graphic styles."));
        return;
    };
    let has_selected_style = doc.graphic_styles.iter().any(|g| app.ui.graphic_styles_panel.selection.contains(&g.name));
    // The panel's state is out of the app while the browser writes it and the thumbnails read the app.
    let mut panel = std::mem::take(&mut app.ui.graphic_styles_panel);
    let looks = look_hashes(&mut panel, app);
    let view = app.ui.graphic_styles_view;
    panel.state.zoom = view.zoom();
    let before = panel.selection.clone();
    let (alt, linked) = (alt_held(ui), app.session.selection_graphic_style().is_some());
    let thumbs = style_thumbs(app, &doc, &looks, panel.preview, store);
    let in_place = view.renames_in_place();
    let source = style_source(thumbs, in_place);
    // The browser's own state (an open rename field, the scroll position) is kept per document contents: a style
    // dragged from contents File › Revert replaced is not this list's. Thumbnail View and the list views keep their
    // own, so a rename open in a row does not move into a tile.
    let browser_id = ui.make_persistent_id(("graphic-styles-browser", uid, reverts, in_place));
    let list = PresetBrowser::<StyleKey>::list_id(browser_id);
    let takes_object = move |drag: &PanelDrag, _: &DropAt<StyleKey>| dropped_object(drag, uid, reverts).is_some();
    // A style dragged from this panel's list.
    let ours = move |drag: &ListDrag<StyleKey>| drag.list == list;
    let svg = |name: &'static str| IconSpec::svg(IconId::new(name));
    let actions = [
        FooterAction::new(svg("library"), tl!(GraphicStyleLibraries::MENU))
            .popup(PopupKind::Menu)
            .pressed(library_panel::any_open::<GraphicStyleLibraries>(&app.ui)),
        FooterAction::new(svg("link-2-off"), tl!("Break Link to Graphic Style")).enabled(linked),
        FooterAction::new(svg("trash-2"), tl!("Delete Graphic Style (Alt-click: without asking)"))
            .enabled(has_selected_style)
            .takes_drops_disabled(true)
            .accepts_drops(ours),
        // A style dropped here is duplicated with or without art selected.
        FooterAction::new(svg("dc-new-item"), tl!("New Graphic Style (Alt-click to name it)"))
            .enabled(selection_len(app) > 0)
            .takes_drops_disabled(true)
            .accepts_drops(ours),
    ];
    let footer: RefCell<Option<FooterOutput>> = RefCell::new(None);
    let mut shown = {
        let items = |key: &StyleKey| {
            let (is_default, multi) = (key == DEFAULT_GRAPHIC_STYLE, targets(app, key).len() > 1);
            let mut rows = Vec::new();
            if !in_place {
                // The browser's own rows, with a Rename… that opens Graphic Style Options.
                rows.extend([
                    Entry::new(ITEM_RENAME.to_string(), tl!("Rename…").to_string()).enabled(!is_default),
                    Entry::new(ITEM_DELETE.to_string(), tl!("Delete").to_string()).enabled(!is_default),
                    Entry::separator(),
                ]);
            }
            rows.extend([
                Entry::new("options".to_string(), tl!("Graphic Style Options…").to_string()).enabled(!is_default && !multi),
                Entry::new("duplicate".to_string(), tl!("Duplicate Graphic Style").to_string()),
                Entry::new("redefine".to_string(), tl!("Redefine Graphic Style").to_string()).enabled(selection_len(app) > 0),
                Entry::new("breakLink".to_string(), tl!("Break Link to Graphic Style").to_string()).enabled(linked_to(app, key)),
            ]);
            rows
        };
        Panel::new(tl!("Graphic Styles"))
            .collection_body()
            .footer(|ui, _| *footer.borrow_mut() = Some(FooterBar::actions(actions.clone()).at_start(AT_START).show_footer(ui)))
            .show(ui, |ui, _| {
                PresetBrowser::new(tl!("Graphic Styles"), Bind::bound(&mut panel.state), &source)
                    .browser_id(browser_id)
                    .select(SelectMode::Multi)
                    .selection(Bind::bound(&mut panel.selection))
                    .view_lock(view.preset_view())
                    .columns(columns)
                    .reorder(PresetReorder::items())
                    .drag_payload(move |drag: &ListDrag<StyleKey>| Some(StyleDrag { document: uid, reverts, name: drag.grabbed.clone() }))
                    .empty(tl!("Select styled art and click New Graphic Style."))
                    .row_menu(if in_place { PresetRowMenu::Standard } else { PresetRowMenu::Host })
                    .row_items(items)
                    .tip(|ui, key| large_tip(app, &thumbs, ui, key))
                    .takes_drop(PresetDrop::new::<PanelDrag>(DropPlace::Between, takes_object))
                    .takes_drop(PresetDrop::new::<PanelDrag>(DropPlace::Onto, takes_object))
                    .takes_drop(PresetDrop::new::<ListDrag<StyleKey>>(DropPlace::Onto, move |drag, at| {
                        ours(drag) && matches!(at, DropAt::Onto(name) if !drag.keys.contains(name))
                    }))
                    .show(ui)
            })
    };
    let events = shown.settle(|_, browser| std::mem::take(&mut browser.events)).unwrap_or_default();
    app.ui.graphic_styles_panel = panel;
    let footer = footer.into_inner();
    if let Some(opener) = footer.as_ref().and_then(|out| out.responses.get(AT_LIBRARY)) {
        Menu::new(tl!(GraphicStyleLibraries::MENU))
            .opened_by(opener, Trigger::Press)
            .show(ui, |ui, _| library_panel::library_menu::<GraphicStyleLibraries>(app, ui));
    }
    for event in events {
        on_event(app, event, alt);
    }
    // The style with the keyboard cursor, which the arrows move without selecting.
    if !in_place
        && rename_key(ui.ctx(), list)
        && let Some(style) = lead_position(ui.ctx(), list).and_then(|at| doc.graphic_styles.get(at))
        && style.name != DEFAULT_GRAPHIC_STYLE
    {
        context_command(app, &style.name, ITEM_RENAME);
    }
    if let Some(out) = footer {
        on_footer(app, &out);
    }
    follow_symbolism_style(app, &before);
}

/// The Symbol Styler and the Symbol Sprayer's User Defined Style take the style last selected, and no style once
/// the panel has none selected. Shift and Cmd/Ctrl selections apply nothing, so they are followed here and not
/// through `Select`.
fn follow_symbolism_style(app: &mut VectorcraftApp, before: &Selection<StyleKey>) {
    let now = &app.ui.graphic_styles_panel.selection;
    if now == before {
        return;
    }
    let style = match now.lead.clone().filter(|l| now.contains(l)) {
        Some(lead) => json!(lead),
        None if selected(app).is_empty() => Value::Null,
        None => return,
    };
    run_status(app, "tool.setOption", json!({"tool": "symbolStyler", "values": {"style": style}}));
}

/// The panel in the pop-up of the Control bar's Style link, under a menu for the pop-up's own view and previews.
fn popover(app: &mut VectorcraftApp, ui: &mut Ui) {
    popup_view::menu_button(ui, popup_menu_rows);
    popup_view::show(app, ui, |app, ui| panel_body(app, ui, POPUP_STYLE_THUMBS, POPOVER_COLUMNS));
}

/// Is the selection linked to style `name` with its look?
fn linked_to(app: &VectorcraftApp, name: &str) -> bool {
    app.session.selection_graphic_style().is_some_and(|(g, linked)| linked && g.name == name)
}

/// Run `cmd`, reporting a failure in the status bar.
fn run_status(app: &mut VectorcraftApp, cmd: &str, params: Value) {
    if let Err(e) = app.run(cmd, params) {
        app.status(e);
    }
}

/// Run `commands` as one undo step and return their results.
fn batch(app: &mut VectorcraftApp, label: &str, commands: Vec<Value>) -> Result<Vec<Value>, String> {
    app.run("command.batch", json!({ "label": label, "commands": commands })).map(|r| r["results"].as_array().cloned().unwrap_or_default())
}

/// Carry out what the browser reported (`alt`: Alt was held in this pass).
fn on_event(app: &mut VectorcraftApp, event: PresetEvent<StyleKey>, alt: bool) {
    match event {
        // A plain click also applies the style (with nothing selected the next object drawn takes it).
        PresetEvent::Select { key, mods, .. } => run_status(app, "graphicStyle.apply", json!({"name": key, "add": mods.alt})),
        PresetEvent::Activate { key, .. } => run_status(app, "ui.graphicStyleOptions", json!({ "name": key })),
        PresetEvent::Rename { key, text, .. } => run_status(app, "graphicStyle.rename", json!({ "name": key, "to": text })),
        PresetEvent::Delete(key) => delete_targets(app, &key, alt),
        PresetEvent::Menu { target, command, .. } if command == ITEM_DELETE => delete_targets(app, &target, alt),
        PresetEvent::Reorder(edit) => reorder(app, edit),
        PresetEvent::Dropped { at, payload, mods, .. } => dropped(app, &at, &payload, mods.alt),
        PresetEvent::Menu { target, command, .. } => context_command(app, &target, &command),
        _ => {}
    }
}

/// A style or styles dragged to a new place in the list: one undo step.
fn reorder(app: &mut VectorcraftApp, edit: EditEvent<ReorderMove<StyleKey>>) {
    if !matches!(edit.phase(), Some(GesturePhase::Commit) | None) {
        return;
    }
    let Some(mv) = edit.value() else { return };
    let commands = mv.keys.iter().enumerate().map(|(i, k)| json!({ "command": "graphicStyle.move", "params": { "name": k, "to": mv.to + i } }));
    if let Err(e) = batch(app, "Move Graphic Style", commands.collect()) {
        app.status(e);
    }
}

/// The object whose look a dropped payload carries: the first of the art dragged from this document's current
/// contents, or the Appearance panel's object from them.
fn dropped_object(drag: &PanelDrag, uid: u64, reverts: u64) -> Option<NodeId> {
    match drag {
        PanelDrag::Art { .. } => drag.artwork_for(uid, reverts)?.first().copied(),
        PanelDrag::Appearance { .. } => drag.appearance_for(uid, reverts),
        _ => None,
    }
}

/// A host payload dropped on the panel, onto a style or between styles.
fn dropped(app: &mut VectorcraftApp, at: &DropAt<StyleKey>, payload: &DropPayload, alt: bool) {
    let onto = match at {
        DropAt::Onto(name) => Some(name.as_str()),
        _ => None,
    };
    let object = app.session.active().and_then(|st| dropped_object(payload.get::<PanelDrag>()?, st.uid, st.reverts));
    let style = payload.get::<ListDrag<StyleKey>>().map(|drag| drag.grabbed.as_str());
    drop_on(app, onto, object, style, alt);
}

/// A drop `onto` a style or between styles of the look of `object` or of the dragged `style`. The object's look
/// becomes a new style, or with Alt held onto a style replaces that style, unless the object is linked to it with its
/// look. A style dropped onto another with Alt held replaces that style with its look.
fn drop_on(app: &mut VectorcraftApp, onto: Option<&str>, object: Option<NodeId>, style: Option<&str>, alt: bool) {
    match (onto, alt, object) {
        (Some(name), true, Some(id)) => {
            if !app.session.graphic_style_of(id).is_some_and(|(g, linked)| linked && g.name == name) {
                run_status(app, "graphicStyle.redefine", json!({ "name": name, "id": id.0 }));
            }
        }
        (_, _, Some(id)) => run_status(app, "graphicStyle.new", json!({ "id": id.0 })),
        (Some(name), true, None) => {
            if let Some(from) = style.filter(|from| *from != name) {
                run_status(app, "graphicStyle.redefine", json!({ "name": name, "from": from }));
            }
        }
        _ => {}
    }
}

/// The context menu's Rename… and Delete in Thumbnail View, where the panel gives every row of the menu.
const ITEM_RENAME: &str = "rename";
const ITEM_DELETE: &str = "delete";

/// Deletes the styles a Delete on `key` acts on, after asking, or at once with `now` (Alt held).
fn delete_targets(app: &mut VectorcraftApp, key: &str, now: bool) {
    let names = doomed(&targets(app, key));
    delete(app, &names, now);
}

/// A row of a style's context menu that is not the browser's own; [`on_event`] runs Delete, which reads Alt.
fn context_command(app: &mut VectorcraftApp, target: &str, command: &str) {
    match command {
        "options" | ITEM_RENAME => run_status(app, "ui.graphicStyleOptions", json!({ "name": target })),
        "duplicate" => duplicate(app, &targets(app, target)),
        "redefine" => run_status(app, "graphicStyle.redefine", json!({ "name": target })),
        "breakLink" => run_status(app, "graphicStyle.breakLink", json!({})),
        _ => {}
    }
}

/// What the footer reported: a button pressed, or a style of the list dropped on New or Delete.
fn on_footer(app: &mut VectorcraftApp, out: &FooterOutput) {
    match &out.dropped {
        Some(dropped) => {
            if let Some(drag) = dropped.payload::<ListDrag<StyleKey>>() {
                footer_drop(app, dropped.index, &drag.grabbed, out.mods.alt);
            }
        }
        None => match out.picked {
            Some(AT_BREAK_LINK) => run_status(app, "graphicStyle.breakLink", json!({})),
            Some(AT_NEW) => {
                if let Err(error) = new_style(app, out.mods.alt) {
                    app.status(error);
                }
            }
            Some(AT_DELETE) => {
                let names = doomed(&selected(app));
                if !names.is_empty() {
                    delete(app, &names, out.mods.alt);
                }
            }
            _ => {}
        },
    }
}

/// The style `grabbed`, dragged from the list, dropped on the footer action `index`: on New it is duplicated at the
/// end, on Delete deleted as the button deletes (at once with `alt`); a highlighted style carries the others.
fn footer_drop(app: &mut VectorcraftApp, index: usize, grabbed: &str, alt: bool) {
    let Some(st) = app.session.active() else { return };
    let names = carried(&st.doc, &selected(app), grabbed);
    match index {
        AT_NEW => duplicate(app, &names),
        AT_DELETE => {
            let names = doomed(&names);
            if !names.is_empty() {
                delete(app, &names, alt);
            }
        }
        _ => {}
    }
}

/// The control of the Control bar's Style pair whose click last opened their popover or moved to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StyleOpener {
    /// The "Style:" link.
    Link,
    /// The chip after it.
    Chip,
}

/// The Control bar's Style link and chip. Both open the Graphic Styles panel in one popover under the chip: a second
/// click on the same control closes it, and a click on the other one leaves it open where it is. The chip shows the
/// style the selection is linked to ([`style_chip`]). Escape gives the keyboard focus back to the control whose click
/// opened the popover. A pass that does not show the pair closes it.
pub(crate) fn style_control(app: &mut VectorcraftApp, ui: &mut Ui) {
    let slot = ui.scope_id().with("graphic_styles_popover");
    // The opener and the pass that last showed the pair: an opener kept from before a pass without the pair is dropped.
    let pass = ui.ctx().cumulative_pass_nr();
    let kept = ui.data(|d| d.get_temp::<(Option<StyleOpener>, u64)>(slot));
    let mut opener = kept.filter(|&(_, shown)| shown.saturating_add(1) >= pass).and_then(|(opener, _)| opener);
    // Both controls report the state the popover had when the pass began; a pass that changes it asks for another.
    let declared = opener.is_some();
    let link = super::option_link(tl!("Style:")).popup(PopupKind::Dialog).expanded(declared).show(ui);
    let Some(chip) = style_chip(app, ui, declared) else {
        ui.data_mut(|d| d.remove::<(Option<StyleOpener>, u64)>(slot));
        return;
    };
    let clicked = if chip.clicked() { Some(StyleOpener::Chip) } else { link.clicked().then_some(StyleOpener::Link) };
    if let Some(clicked) = clicked {
        opener = (opener != Some(clicked)).then_some(clicked);
    }
    // The popover hangs from the pair, so that a press on either control is not one outside it, moved along to start
    // where the chip does.
    let (pair, rtl) = (link.response.rect.union(chip.response.rect), app.ui_direction().is_rtl());
    let shift = if rtl { chip.response.rect.right() - pair.right() } else { chip.response.rect.left() - pair.left() };
    let mut open = opener.is_some();
    let focus_back = if opener == Some(StyleOpener::Link) { &link.response } else { &chip.response };
    Popover::new(tl!("Graphic Styles"), Bind::bound(&mut open))
        .collection_body()
        .overlay(|overlay| {
            overlay
                .place(Place::anchored(Anchor::Rect(pair), Side::Below, Align::Start).offset(vec2(shift, 0.0)))
                .opened_by(focus_back, Trigger::Manual)
                .opener_anchor(Anchor::Rect(pair))
        })
        .show(ui, |ui, _| popover(app, ui));
    if open != declared {
        ui.ctx().request_repaint();
    }
    // A run that only measures the bar also visits a pair that a narrow bar leaves out, so it does not count as showing it.
    if !super::measuring(ui) {
        ui.data_mut(|d| d.insert_temp(slot, (opener.filter(|_| open), pass)));
    }
}

/// The Style chip: the thumbnail of the style the selection is linked to, white while it is linked to none, beside the
/// dropdown arrow, which reports whether the popover it opens is `open`. `None` without a document.
fn style_chip(app: &mut VectorcraftApp, ui: &mut Ui, open: bool) -> Option<ButtonOutput> {
    let doc = app.session.active().map(|d| d.doc.clone())?;
    let mut panel = std::mem::take(&mut app.ui.graphic_styles_panel);
    let looks = look_hashes(&mut panel, app);
    let linked: Option<StyleKey> = app.session.selection_graphic_style().filter(|(_, linked)| *linked).map(|(g, _)| g.name.clone());
    let thumbs = style_thumbs(app, &doc, &looks, panel.preview, STYLE_THUMBS);
    app.ui.graphic_styles_panel = panel;
    let shown = linked.clone().unwrap_or_default();
    // Decorative: the chip's description names the style.
    let face = Picture::painter("", ThumbAspect::SQUARE, move |cx, rect| {
        paint_thumb(cx, rect, STYLE_THUMBS, &thumbs, &shown);
    });
    let chip = Button::new(tl!("Graphic Styles"))
        .painted("")
        .picture(ThumbAspect::SQUARE, face)
        .trailing_icon(IconId::new("chevron-down"))
        .frame(ButtonFrame::Dropdown)
        .popup(PopupKind::Dialog)
        .expanded(open);
    let chip = match linked {
        Some(name) => chip.description(name),
        None => chip,
    };
    Some(chip.show(ui))
}

/// A new style from the selection, first asking for its name (`ask`) in Graphic Style Options.
fn new_style(app: &mut VectorcraftApp, ask: bool) -> Result<(), String> {
    let command = if ask { "ui.graphicStyleOptions" } else { "graphicStyle.new" };
    app.run(command, json!({})).map(|_| ())
}

/// The styles a style dragged from the panel carries: every highlighted style (`sel`) in panel
/// order when the dragged style `name` is one of them, else that style alone.
fn carried(d: &Document, sel: &[String], name: &str) -> Vec<String> {
    if sel.iter().any(|s| s == name) {
        d.graphic_styles.iter().filter(|g| sel.contains(&g.name)).map(|g| g.name.clone()).collect()
    } else {
        vec![name.to_string()]
    }
}

/// Duplicates `names` (`graphicStyle.duplicate`, each copy at the end of the list) in one undo
/// step and highlights the copies. A failure is shown in the status bar and changes nothing.
fn duplicate(app: &mut VectorcraftApp, names: &[String]) {
    let made = if let [name] = names {
        app.run("graphicStyle.duplicate", json!({ "name": name })).map(|r| vec![r])
    } else {
        let commands = names.iter().map(|n| json!({ "command": "graphicStyle.duplicate", "params": { "name": n } })).collect();
        batch(app, "Duplicate Graphic Style", commands)
    };
    match made {
        Ok(made) => select(app, made.iter().filter_map(|r| r["name"].as_str().map(str::to_string)).collect()),
        Err(e) => app.status(e),
    }
}

/// Delete `names` after asking, or at once with `now` (Alt-click).
fn delete(app: &mut VectorcraftApp, names: &[String], now: bool) {
    let params = json!({ "names": names });
    if now {
        app.run("graphicStyle.delete", params).ok();
        return;
    }
    let message = match names {
        [n] => crate::i18n::fmt(tl!("Delete the graphic style “{name}”?"), &[("name", n)]),
        _ => crate::i18n::tn(names.len() as u64, "Delete this {n} graphic style?", "Delete these {n} graphic styles?"),
    };
    crate::dialogs::confirm::ask_in_document_contents(
        app,
        &message,
        tl!("Objects using them keep their look but are no longer linked."),
        "graphicStyle.delete",
        params,
    );
}

// ---------- the panel menu ----------

/// The id prefix of the panel menu's rows that are not catalog commands; [`run`] runs them.
const ROW: &str = "ui.graphicStyles";

fn id(row: &str) -> String {
    format!("{ROW}.{row}")
}

fn cmd(row: &str) -> PanelRow {
    PanelRow::Command(CommandRef::new(id(row)))
}

fn view_ref(view: View) -> CommandRef {
    CommandRef::with_params("ui.panelView", json!({ "panel": "graphicStyles", "view": view }))
}

/// Override Character Color, which turns the preference over.
fn override_ref(app: &VectorcraftApp) -> CommandRef {
    CommandRef::with_params("graphicStyle.setOptions", json!({ "overrideCharColor": !app.session.prefs.override_char_color }))
}

/// Save Graphic Style Library… of the styles selected in the panel.
fn save_library(names: &[String]) -> CommandRef {
    CommandRef::with_params("ui.saveGraphicStyleLibrary", json!({ "names": names }))
}

/// The panel menu's rows, in production's order.
pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    let mut rows = vec![
        cmd("new"),
        cmd("duplicate"),
        cmd("merge"),
        cmd("delete"),
        PanelRow::Command(CommandRef::new("graphicStyle.breakLink")),
        PanelRow::Separator,
        cmd("selectUnused"),
        PanelRow::Command(CommandRef::new("graphicStyle.sortByName")),
        PanelRow::Separator,
    ];
    rows.extend(View::ALL.iter().map(|(v, _)| PanelRow::Command(view_ref(*v))));
    let mut libraries = library_panel::library_rows::<GraphicStyleLibraries>(app);
    libraries.extend([PanelRow::Separator, PanelRow::Command(CommandRef::new("window.graphicStyleLibrary.other"))]);
    rows.extend([
        PanelRow::Separator,
        cmd("square"),
        cmd("text"),
        PanelRow::Command(override_ref(app)),
        PanelRow::Separator,
        cmd("options"),
        PanelRow::Submenu(tl!("Open Graphic Style Library").into(), libraries),
        PanelRow::Command(save_library(&selected(app))),
    ]);
    rows
}

/// The rows of the pop-up's menu ([`popover`]): its view and what its thumbnails show the styles on.
fn popup_menu_rows() -> Vec<PanelRow> {
    let row = |command| PanelRow::Command(popup_view::command(command));
    let mut rows: Vec<PanelRow> = View::ALL.iter().map(|(v, _)| row(view_ref(*v))).collect();
    rows.extend([PanelRow::Separator, row(CommandRef::new(id("square"))), row(CommandRef::new(id("text")))]);
    rows
}

/// The enabled and checked state of the menu's rows, and of [`popup_menu_rows`]: Merge needs two or more selected
/// styles, Delete a selected style other than the Default, Options and Duplicate exactly one.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let sel = selected(app);
    let one = sel.len() == 1;
    let preview = app.ui.graphic_styles_panel.preview;
    let enabled = [
        ("new", selection_len(app) > 0),
        ("duplicate", one),
        ("merge", sel.len() > 1),
        ("delete", sel.iter().any(|name| name != DEFAULT_GRAPHIC_STYLE)),
        ("selectUnused", app.session.active().is_some()),
        ("options", one && sel[0] != DEFAULT_GRAPHIC_STYLE),
    ];
    for (row, on) in enabled {
        states.set(CommandRef::new(id(row)), CommandState::new().enabled(on));
    }
    states.set(CommandRef::new(id("square")), CommandState::new().checked(preview == Preview::Square));
    states.set(CommandRef::new(id("text")), CommandState::new().checked(preview == Preview::Text));
    states.set(CommandRef::new("graphicStyle.breakLink"), CommandState::new().enabled(app.session.selection_graphic_style().is_some()));
    states.set(override_ref(app), CommandState::new().checked(app.session.prefs.override_char_color));
    states.set(save_library(&sel), CommandState::new().enabled(app.session.active().is_some()));
    for (v, _) in View::ALL {
        states.set(view_ref(v), CommandState::new().checked(app.ui.graphic_styles_view == v));
    }
    let popup = &app.ui.popup_views.graphic_styles;
    let mut popup_row = |command, label, on| {
        states.set(popup_view::command(command), CommandState::new().title(crate::i18n::t(label)).checked(on));
    };
    for (v, label) in View::ALL {
        popup_row(view_ref(v), label, popup.view == v);
    }
    popup_row(CommandRef::new(id("square")), "Use Square for Previews", popup.preview == Preview::Square);
    popup_row(CommandRef::new(id("text")), "Use Text for Previews", popup.preview == Preview::Text);
    let names = [
        ("new", "New Graphic Style…"),
        ("duplicate", "Duplicate Graphic Style"),
        ("merge", "Merge Graphic Styles"),
        ("delete", "Delete Graphic Style"),
        ("selectUnused", "Select All Unused"),
        ("square", "Use Square for Previews"),
        ("text", "Use Text for Previews"),
        ("options", "Graphic Style Options…"),
    ];
    let rows = names.into_iter().map(|(row, label)| (CommandRef::new(id(row)), label));
    let views = View::ALL.into_iter().map(|(v, label)| (view_ref(v), label));
    crate::panels::name_rows(states, rows.chain(views).chain([(override_ref(app), "Override Character Color")]));
}

/// Run the panel-menu row `id` (an id under `ui.graphicStyles`), for the pop-up with the param `popup` true.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Result<Value, String> {
    popup_view::run(app, params, |app| run_row(app, id))?
}

/// [`run`] for the settings in place, the panel's or the pop-up's.
fn run_row(app: &mut VectorcraftApp, id: &str) -> Result<Value, String> {
    let sel = selected(app);
    match id.strip_prefix(ROW).and_then(|row| row.strip_prefix('.')) {
        Some("new") => new_style(app, true)?,
        Some("duplicate") => duplicate(app, &sel),
        // Merged in panel order, which `selected` keeps.
        Some("merge") => return app.run("ui.mergeGraphicStyles", json!({ "names": sel })),
        Some("delete") => delete(app, &doomed(&sel), false),
        Some("selectUnused") => {
            let names: Vec<String> = serde_json::from_value(app.run("graphicStyle.unused", json!({}))?["names"].clone()).unwrap_or_default();
            select(app, names);
        }
        Some("options") => match sel.as_slice() {
            [name] => return app.run("ui.graphicStyleOptions", json!({ "name": name })),
            _ => return Err("Graphic Style Options needs one selected style".into()),
        },
        Some("square") => app.ui.graphic_styles_panel.preview = Preview::Square,
        Some("text") => app.ui.graphic_styles_panel.preview = Preview::Text,
        _ => return Err(format!("`{id}` isn't a Graphic Styles panel command")),
    }
    Ok(Value::Null)
}

// ---------- libraries ----------

/// A style of a library as the library panel shows it.
pub(crate) struct LibStyle {
    lib: Arc<StyleLibrary>,
    index: usize,
    /// Its [`look_hash`].
    look: u64,
}

impl LibStyle {
    fn style(&self) -> &GraphicStyle {
        &self.lib.styles[self.index]
    }
}

/// A library's styles as the library panel shows them.
type LibStyles = Arc<Vec<LibStyle>>;

thread_local! {
    /// The libraries the library panel showed, with their styles' looks (computed once per library and color context).
    static SHOWN_LIBS: RefCell<Vec<(Arc<StyleLibrary>, u64, LibStyles)>> = const { RefCell::new(Vec::new()) };
}

/// `lib`'s styles with their looks.
fn shown_library(lib: Arc<StyleLibrary>) -> LibStyles {
    SHOWN_LIBS.with(|c| {
        let mut c = c.borrow_mut();
        let color = super::color_key();
        if let Some((_, _, shown)) = c.iter().find(|(l, k, _)| Arc::ptr_eq(l, &lib) && *k == color) {
            return shown.clone();
        }
        let paints = Paints::library(&lib);
        let (brush_hash, ink_hash) = (paints.brush_hash(&lib.styles), paints.ink_hash(&lib.styles));
        let look = |g: &GraphicStyle| look_hash(paints, brush_hash, ink_hash, g);
        let shown: LibStyles =
            Arc::new(lib.styles.iter().enumerate().map(|(index, g)| LibStyle { lib: lib.clone(), index, look: look(g) }).collect());
        if c.len() >= 16 {
            c.remove(0);
        }
        c.push((lib, color, shown.clone()));
        shown
    })
}

/// Style `g` in words (the library panel's list tooltips): its fills, strokes and effects, and its
/// transparency.
fn describe(g: &GraphicStyle) -> String {
    let ap = &g.appearance;
    let count = |fill: bool| match ap.items.iter().filter(|i| i.is_fill() == fill).count() {
        0 => None,
        n if fill => Some(crate::i18n::tn(n as u64, "{n} fill", "{n} fills")),
        n => Some(crate::i18n::tn(n as u64, "{n} stroke", "{n} strokes")),
    };
    let mut parts: Vec<String> = [count(true), count(false)].into_iter().flatten().collect();
    let effects = ap.effects.iter().filter_map(|e| vectorcraft_render::effects::effect_info(&e.id));
    parts.extend(effects.map(|e| e.label.trim_end_matches('…').to_string()));
    if g.opacity < 1.0 {
        parts.push(crate::i18n::fmt(tl!("{percent}% opacity"), &[("percent", &format!("{}", (g.opacity * 100.0).round()))]));
    }
    if g.blend != BlendMode::Normal {
        parts.push(tl!(g.blend.label()).to_string());
    }
    parts.join(", ")
}

/// Graphic style libraries in library panels (engine: `graphicStyle.libraries`,
/// `graphicStyle.addFromLibrary`…).
pub(crate) struct GraphicStyleLibraries;

impl LibraryKind for GraphicStyleLibraries {
    const KIND: &'static str = "graphicStyles";
    const OPEN: &'static str = "window.graphicStyleLibrary";
    const LIST: &'static str = "graphicStyle.libraries";
    const LOAD: &'static str = "graphicStyle.loadLibrary";
    const MENU: &'static str = "Graphic Style Libraries Menu";
    const ADD: &'static str = "Add to Graphic Styles";
    /// Styles need room to show their effects.
    const VIEW: super::swatches::View = super::swatches::View::LargeThumb;
    type Lib = LibStyles;
    type Items = Vec<LibStyle>;
    type Item = LibStyle;
    type Thumbs = ThumbLook;

    fn list(app: &VectorcraftApp) -> Vec<LibraryRef> {
        let libs = stylelib::libraries(&app.session).into_iter();
        libs.map(|l| LibraryRef { submenu: library_panel::submenu(l.category), id: l.id, name: l.name }).collect()
    }
    fn get(app: &VectorcraftApp, id: &str) -> Option<(String, Self::Lib)> {
        stylelib::library(&app.session, id).map(|(info, lib)| (info.name, shown_library(lib)))
    }
    fn find(app: &VectorcraftApp, key: &str) -> Option<(String, String, usize)> {
        stylelib::library(&app.session, key).map(|(info, lib)| (info.id, info.name, lib.len()))
    }
    fn path(app: &VectorcraftApp, id: &str) -> Option<String> {
        app.session.style_libraries.path(id).map(str::to_string)
    }
    fn same(a: &Self::Lib, b: &Self::Lib) -> bool {
        Arc::ptr_eq(a, b)
    }
    fn rows<'a>(lib: &'a Self::Lib, _id: &str) -> Vec<Row<'a, LibStyle>> {
        lib.iter().enumerate().map(|(index, s)| Row { name: &s.style().name, item: Some((s, library_panel::ItemIndex::Flat(index))) }).collect()
    }
    fn item_at(items: &Self::Items, index: library_panel::ItemIndex) -> Option<&Self::Item> {
        index.in_flat(items)
    }
    /// A built-in library's style in the UI language; a User Defined or loaded library's style as
    /// it is named.
    fn label<'a>(id: &str, name: &'a str) -> Cow<'a, str> {
        super::label_or_name(name, STYLE_LIBRARIES.iter().any(|b| b.id == id)).into()
    }
    /// Find matches a style's name as shown and as stored.
    fn row(id: &str, s: &LibStyle, label: &str) -> PresetRow<LibraryKey> {
        let name = s.style().name.clone();
        let key = LibraryKey { panel: library_panel::panel_id(Self::KIND, id), name: name.clone(), folder: false };
        let mut row = PresetRow::item(key, label, 0);
        row.search_name = Some(name);
        row
    }
    fn thumbs(app: &VectorcraftApp, _: &LibStyles, _: &[library_panel::ItemIndex]) -> ThumbLook {
        ThumbLook::of(app, app.ui.graphic_styles_panel.preview)
    }
    /// The style on the Graphic Styles panel's preview shape.
    fn thumb(look: &ThumbLook, cx: &ContentPainterCx<'_>, r: Rect, s: &LibStyle) {
        let source = LibThumbs { style: s, look: *look };
        paint_thumb(cx, r, "vc-style-lib-thumbs", &source, &s.style().name);
    }
    fn describe(s: &LibStyle) -> String {
        describe(s.style())
    }
    /// Adds the style and applies it to the selection (Alt: on top of its appearance), as one step; with nothing
    /// selected, the next object drawn takes it.
    fn click(app: &mut VectorcraftApp, ui: &Ui, id: &str, name: &str) {
        run_status(app, "graphicStyle.addFromLibrary", json!({"library": id, "name": name, "apply": true, "add": alt_held(ui)}));
    }
    fn add(app: &mut VectorcraftApp, id: &str, names: Vec<String>) {
        run_status(app, "graphicStyle.addFromLibrary", json!({"library": id, "names": names}));
    }
    fn menu_tail(app: &mut VectorcraftApp, ui: &mut Ui) {
        Divider::horizontal().show(ui);
        // As a command, so its file dialog, shown off the UI thread, loads the library when it
        // answers.
        MenuItem::command(CommandRef::new("window.graphicStyleLibrary.other")).show(ui);
        MenuItem::command(save_library(&selected(app))).show(ui);
    }
}

/// `window.graphicStyleLibrary {library}`: open a graphic style library in its own panel
/// (`library` null closes every graphic style library panel).
pub(crate) fn open_library(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    library_panel::open_command::<GraphicStyleLibraries>(app, p)
}

/// `graphicStyle.loadLibrary` params, then open the library in its panel.
pub(crate) fn load_library(app: &mut VectorcraftApp, params: Value) -> Result<Value, String> {
    library_panel::load_and_open::<GraphicStyleLibraries>(app, params)
}

/// Other Library…: load the library (or document) at `path`, else one picked in an open dialog.
pub(crate) fn other_library(app: &mut VectorcraftApp, path: Option<String>) -> Result<Value, String> {
    let filters = library_panel::library_pick_filters(GraphicStyleLibraries::KIND);
    library_panel::pick_library_file(app, path, filters, load_library)
}

/// The id prefix of the Window → Graphic Style Libraries → User Defined slots.
pub(crate) const USER_SLOT: &str = "window.userGraphicStyleLibrary";

/// The User Defined library slot `id` (`window.userGraphicStyleLibrary3`) stands for.
pub(crate) fn user_library(app: &VectorcraftApp, id: &str) -> Option<LibraryInfo> {
    library_panel::user_slot(id, USER_SLOT, stylelib::libraries(&app.session))
}

/// Window → Graphic Style Libraries.
pub(crate) fn window_menu() -> Vec<crate::menus::Node> {
    const SLOTS: [&str; 10] = [
        "window.userGraphicStyleLibrary1",
        "window.userGraphicStyleLibrary2",
        "window.userGraphicStyleLibrary3",
        "window.userGraphicStyleLibrary4",
        "window.userGraphicStyleLibrary5",
        "window.userGraphicStyleLibrary6",
        "window.userGraphicStyleLibrary7",
        "window.userGraphicStyleLibrary8",
        "window.userGraphicStyleLibrary9",
        "window.userGraphicStyleLibrary10",
    ];
    let open = |b: &'static vectorcraft_doc::style_libs::BuiltinStyleLibrary| cp(b.name, GraphicStyleLibraries::OPEN, json!({ "library": b.id }));
    let mut items: Vec<crate::menus::Node> = STYLE_LIBRARIES.iter().map(open).collect();
    items.extend([
        Sep,
        sub("User Defined", SLOTS.iter().map(|&id| c("User Library", id)).collect()),
        Sep,
        c("Other Library…", "window.graphicStyleLibrary.other"),
        c("Save Graphic Style Library…", "ui.saveGraphicStyleLibrary"),
    ]);
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::{confirm, graphic_style_options};
    use crate::tests::panel_harness::duotone;
    use crate::tests::picks::{answer_dialog, open_dialogs};
    use craft::keymap::Mods;
    use craft::ui::dialog::{DialogId, dialog_id};
    use vectorcraft_engine::Session;

    /// An app with a window, on a document holding one rectangle.
    fn app() -> VectorcraftApp {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        app
    }

    fn names(app: &VectorcraftApp) -> Vec<String> {
        app.session.active().unwrap().doc.graphic_styles.iter().map(|g| g.name.clone()).collect()
    }

    #[test]
    fn new_graphic_style_reports_when_no_drawing_can_open_its_dialog() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        for _ in 0..2 {
            let error = app.run("ui.graphicStyles.new", json!({})).unwrap_err();
            assert!(error.contains("no document"));
            assert!(open_dialog(&app, graphic_style_options::KIND).is_none());
            app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
            let before = names(&app);
            let steps = app.session.active().unwrap().history.undo.len();
            assert_eq!(app.run("ui.graphicStyles.new", json!({})).unwrap(), Value::Null);
            let dialog = open_dialog(&app, graphic_style_options::KIND).expect("a reopened drawing can name a new style");
            assert_eq!(names(&app), before, "opening the name dialog creates no style");
            assert_eq!(app.session.active().unwrap().history.undo.len(), steps);
            let ctx = app.ui_ctx.clone().unwrap();
            app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog));
            app.session.execute("file.close", &json!({"index": 0})).unwrap();
        }
    }

    #[test]
    fn a_dragged_graphic_style_carries_the_source_document_to_the_canvas() {
        use craft::ui::runtime::drag;
        use craft::ui::testing::Fixture;

        let mut app = app();
        app.run("graphicStyle.new", json!({"name": "Dragged Style"})).unwrap();
        let document = app.session.active().unwrap().uid;
        let app = RefCell::new(app);
        let mut fixture = Fixture::new(move |ui| show(&mut app.borrow_mut(), ui));
        fixture.room(egui::vec2(300.0, 600.0)).settle();
        let from = fixture.by_label("Dragged Style").unwrap().center();
        fixture.drag_hold_at(from, egui::vec2(0.0, 40.0));
        let carried = drag::active::<StyleDrag>(fixture.ctx()).expect("the Graphic Styles browser supplies the canvas payload");
        assert_eq!(carried.document, document);
        assert_eq!(carried.name, "Dragged Style");
    }

    fn doc(app: &VectorcraftApp) -> Document {
        (*app.session.active().unwrap().doc).clone()
    }

    /// Is the open question one that runs `graphicStyle.delete` on OK?
    fn asks_delete(app: &VectorcraftApp) -> bool {
        confirm::open_question(app).is_some_and(|(_, _, command)| command == "graphicStyle.delete")
    }

    /// The open dialog with key `key`.
    fn open_dialog(app: &VectorcraftApp, key: &str) -> Option<DialogId> {
        open_dialogs(app).into_iter().find(|d| d.key.as_deref() == Some(key)).map(|d| d.id)
    }

    #[test]
    fn a_delete_event_asks_then_deletes_every_selected_style() {
        let mut app = app();
        app.session.execute("graphicStyle.new", &json!({"name": "Mine"})).unwrap();
        let before = names(&app);
        let unused: Vec<String> = serde_json::from_value(app.session.execute("graphicStyle.unused", &json!({})).unwrap()["names"].clone()).unwrap();
        assert_eq!(unused.len(), 4);
        select(&mut app, unused.clone());
        on_event(&mut app, PresetEvent::Delete(unused[0].clone()), false);
        assert_eq!(names(&app), before, "nothing goes before OK");
        assert!(asks_delete(&app));
        answer_dialog(&mut app, dialog_id(confirm::KIND), &[], true);
        assert_eq!(names(&app), ["Mine"], "OK deletes every selected style");
        assert!(selected(&app).is_empty());
        // Alt deletes at once.
        on_event(&mut app, PresetEvent::Delete("Mine".into()), true);
        assert!(names(&app).is_empty() && confirm::open_question(&app).is_none());
    }

    #[test]
    fn delete_confirmation_keeps_matching_styles_in_another_drawing() {
        let mut app = app();
        app.run("graphicStyle.new", json!({"name": "Mine"})).unwrap();
        let source = app.session.active().unwrap().uid;
        on_event(&mut app, PresetEvent::Delete("Mine".into()), false);
        assert!(asks_delete(&app));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        assert_ne!(app.session.active().unwrap().uid, source);
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 25})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Mine"})).unwrap();
        let before = names(&app);
        let undo = app.session.active().unwrap().history.undo.len();

        answer_dialog(&mut app, dialog_id(confirm::KIND), &[], true);
        assert_eq!(names(&app), before, "the other tab keeps its identically named style");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert_eq!(app.ui.status, "This dialog was opened in a different document.");
        assert!(app.session.set_active(0));
        assert!(doc(&app).graphic_style_index("Mine").is_some(), "the source style still needs a fresh confirmation");
    }

    #[test]
    fn delete_confirmation_keeps_the_style_restored_by_revert() {
        let mut app = app();
        app.run("graphicStyle.new", json!({"name": "Mine"})).unwrap();
        let file = std::env::temp_dir().join(format!("vectorcraft-style-delete-revert-{}.vectorcraft", std::process::id()));
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
        app.run("file.saveAs", json!({"path": file.to_string_lossy()})).unwrap();
        let saved = doc(&app);
        let index = saved.graphic_style_index("Mine").unwrap();
        let st = app.session.active().unwrap();
        let (uid, reverts) = (st.uid, st.reverts);

        app.run("paint.setFill", json!({"color": "#b32f5f"})).unwrap();
        app.run("graphicStyle.redefine", json!({"name": "Mine"})).unwrap();
        on_event(&mut app, PresetEvent::Delete("Mine".into()), false);
        assert!(asks_delete(&app));
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let _ = std::fs::remove_file(file);
        let st = app.session.active().unwrap();
        assert_eq!((st.uid, st.reverts), (uid, reverts + 1));
        assert_eq!(doc(&app).graphic_style_index("Mine"), Some(index));
        let undo = st.history.undo.len();

        answer_dialog(&mut app, dialog_id(confirm::KIND), &[], true);
        assert_eq!(doc(&app).graphic_style_index("Mine"), Some(index), "the restored style stays");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert_eq!(app.ui.status, "The document was reverted. Reopen this dialog to continue.");
    }

    #[test]
    fn thumbnails_are_versioned_by_look_and_change_when_a_style_changes() {
        let mut app = app();
        let mut panel = GraphicStylesPanel::default();
        let request = ThumbRequest::for_cell(40.0, 1.0);
        let rev = |app: &VectorcraftApp, panel: &mut GraphicStylesPanel, i: usize, preview: Preview| {
            let d = doc(app);
            let looks = look_hashes(panel, app);
            style_thumbs(app, &d, &looks, preview, STYLE_THUMBS).revision(&d.graphic_styles[i].name, &request)
        };
        app.session.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        app.session.execute("graphicStyle.new", &json!({"name": "Red"})).unwrap();
        let i = doc(&app).graphic_style_index("Red").unwrap();
        let (red, first) = (rev(&app, &mut panel, i, Preview::Square), rev(&app, &mut panel, 0, Preview::Square));
        let settings = vectorcraft_color::cms::ColorSettings { cmyk: vectorcraft_color::cms::FOGRA51_CMYK.into(), ..Default::default() };
        let cms = Arc::new(vectorcraft_color::cms::Cms::new(&settings).unwrap());
        vectorcraft_color::cms::with_active(cms, || {
            let changed = rev(&app, &mut panel, i, Preview::Square);
            assert_ne!(changed, red, "a profile change refreshes the memoized style look");
            assert_eq!(changed, rev(&app, &mut panel, i, Preview::Square), "idle frames reuse the style picture");
        });
        // An unrelated edit keeps the revision; each preview shape has its own.
        app.session.execute("shape.ellipse", &json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap();
        assert_eq!(rev(&app, &mut panel, i, Preview::Square), red);
        assert_ne!(rev(&app, &mut panel, i, Preview::Text), red);
        // Redefining the style changes its look only.
        let rect = doc(&app).layers[0].children().unwrap()[0].id;
        app.session.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [rect.0]})).unwrap();
        app.session.execute("graphicStyle.redefine", &json!({"name": "Red", "id": rect.0})).unwrap();
        assert_ne!(rev(&app, &mut panel, i, Preview::Square), red);
        assert_eq!(rev(&app, &mut panel, 0, Preview::Square), first);
        let d = doc(&app);
        let img = render(Paints::of(&d), &d.graphic_styles[i], ThumbLook::of(&app, Preview::Square), 40).unwrap();
        assert_eq!(img.pixels[20 * img.size[0] + 20], Color32::from_rgb(0, 0, 255));
        assert_eq!(img.pixels[2 * img.size[0] + 2], Color32::WHITE);
    }

    /// Library memoization includes rendering settings and keeps empty libraries empty.
    #[test]
    fn library_style_thumbnails_follow_color_settings() {
        let lib = Arc::new(StyleLibrary {
            name: "Plain".into(),
            styles: vec![GraphicStyle::new("Gray", Appearance::basic(Paint::solid(Color::gray(0.9)), Paint::None, 0.0))],
            ..Default::default()
        });
        let before = shown_library(lib.clone());
        let settings = vectorcraft_color::cms::ColorSettings { cmyk: vectorcraft_color::cms::FOGRA51_CMYK.into(), ..Default::default() };
        let cms = Arc::new(vectorcraft_color::cms::Cms::new(&settings).unwrap());
        vectorcraft_color::cms::with_active(cms, || {
            let after = shown_library(lib.clone());
            assert_ne!(before[0].look, after[0].look, "a library's pictures change with its rendering settings");
            assert!(Arc::ptr_eq(&after, &shown_library(lib)), "idle frames reuse the library looks");
            assert!(shown_library(Arc::new(StyleLibrary::default())).is_empty(), "an empty library has no stale pictures");
        });
    }

    /// A library style's thumbnail draws the stroke with the library's brush, as the document the
    /// library was saved from does, and is made again when that brush changes.
    #[test]
    fn a_library_thumbnail_draws_the_librarys_brush() {
        let mut app = app();
        app.run("brush.new", json!({"type": "calligraphic", "name": "Wide Nib", "params": {"angle": 30, "roundness": 20, "size": 28}})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 40})).unwrap()["id"].clone();
        app.run("brush.apply", json!({"ids": [id], "name": "Wide Nib"})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Inked", "id": id})).unwrap();
        let data = app.run("graphicStyle.saveLibrary", json!({"names": ["Inked"]})).unwrap()["data"].clone();
        let key = app.run("graphicStyle.loadLibrary", json!({"data": data, "name": "inks.vcstyles"})).unwrap()["library"].clone();
        let lib = stylelib::library(&app.session, key.as_str().unwrap()).unwrap().1;
        let look = ThumbLook::of(&app, Preview::Square);
        let picture = |paints: Paints, g: &GraphicStyle| render(paints, g, look, 40).unwrap().pixels;
        let d = doc(&app);
        let own = picture(Paints::of(&d), d.graphic_style("Inked").unwrap());
        let style = &lib.styles[0];
        assert!(picture(Paints::library(&lib), style) == own);
        let without = StyleLibrary { brushes: vec![], ..(*lib).clone() };
        assert!(picture(Paints::library(&without), style) != own);
        assert_ne!(shown_library(lib.clone())[0].look, shown_library(Arc::new(without))[0].look);
    }

    #[test]
    fn a_library_style_with_a_brushed_stroke_tracks_the_whole_brush_list() {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        let plain = GraphicStyle::new("Plain", Appearance { items: vec![AppearanceItem::Stroke(stroke.clone())], ..Default::default() });
        stroke.brush = Some("Nib".into());
        let inked = GraphicStyle::new("Inked", Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() });
        let nib = |name: &str, size: f64| json!({"name": name, "type": "calligraphic", "angle": 30.0, "roundness": 20.0, "size": size});
        let mut lib = StyleLibrary { styles: vec![inked, plain], brushes: vec![nib("Nib", 10.0), nib("Other", 20.0)], ..Default::default() };
        let original = shown_library(Arc::new(lib.clone()));
        // Pattern tiles and brush artwork can use Other even though Inked only names Nib.
        lib.brushes[1] = nib("Other", 40.0);
        let updated = shown_library(Arc::new(lib));
        assert_ne!(updated[0].look, original[0].look, "the brushed style tracks changes to other brushes");
        assert_eq!(updated[1].look, original[1].look, "the plain stroke keeps its thumbnail hash");
    }

    /// A style whose only brushed strokes are in its pattern's tile draws them with the library's
    /// brushes, and its thumbnail is made again when those brushes change.
    #[test]
    fn a_library_thumbnail_draws_the_brushes_of_its_pattern_tiles() {
        let app = app();
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        stroke.brush = Some("Nib".into());
        let tile_art = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
        let line = Node::path(NodeId(1), shapes::rectangle(craft_geom::Rect::new(2.0, 2.0, 18.0, 18.0)), tile_art);
        let hatch = PatternDef { tile: craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0), ..PatternDef::new("Hatch", vec![Arc::new(line)]) };
        let fill = Paint::Pattern { pattern: "Hatch".into(), xf: Default::default() };
        let hatched = GraphicStyle::new("Hatched", Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(fill))], ..Default::default() });
        let nib = |size: f64| json!({"name": "Nib", "type": "calligraphic", "angle": 30.0, "roundness": 20.0, "size": size});
        let lib = StyleLibrary { styles: vec![hatched], patterns: vec![hatch], brushes: vec![nib(10.0)], ..Default::default() };
        let wider = StyleLibrary { brushes: vec![nib(40.0)], ..lib.clone() };
        let without = StyleLibrary { brushes: vec![], ..lib.clone() };

        let look = ThumbLook::of(&app, Preview::Square);
        let picture = |lib: &StyleLibrary| render(Paints::library(lib), &lib.styles[0], look, 40).unwrap().pixels;
        assert!(picture(&lib) != picture(&without), "the tile strokes are drawn with the library's brush");
        let looks = |lib: StyleLibrary| shown_library(Arc::new(lib))[0].look;
        assert_ne!(looks(lib.clone()), looks(wider), "the thumbnail follows the brushes the tile uses");
        assert_ne!(looks(lib), looks(without));
    }

    /// Is `c` the slash's red?
    fn red(c: Color32) -> bool {
        c.r() > 180 && c.g() < 70 && c.b() < 70
    }

    /// Is `c` near black?
    fn dark(c: Color32) -> bool {
        c.r() < 90 && c.g() < 90 && c.b() < 90
    }

    /// A style's thumbnail in a CMYK document shows its colors as that document's page draws them,
    /// opaque or translucent, and is made again when the document's color mode changes.
    #[test]
    fn a_style_thumbnail_takes_the_documents_color_mode() {
        let app = app();
        let (rgb, cmyk) = (Document::new(100.0, 100.0), Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk));
        for opacity in [1.0, 0.5] {
            let mut g = GraphicStyle::new("Gray", Appearance::basic(Paint::solid(Color::gray(0.9)), Paint::None, 0.0));
            g.opacity = opacity;
            let centre = |d: &Document| {
                let img = render(Paints::of(d), &g, ThumbLook::of(&app, Preview::Square), 40).unwrap();
                img.pixels[20 * img.size[0] + 20].to_array()
            };
            // The same square drawn on a CMYK page, on white.
            let mut page = cmyk.clone();
            let mut square = Node::path(page.alloc_id(), shapes::rectangle(craft_geom::Rect::new(22.0, 22.0, 78.0, 78.0)), g.appearance.clone());
            square.opacity = opacity;
            let layer = page.layers[0].id;
            page.insert(Some(layer), 0, square).unwrap();
            let page_rect = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
            let want = vectorcraft_render::Renderer::new().render_region(&page, page_rect, 0.4, true).pixel(20, 20);
            let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1);
            assert!(near(centre(&cmyk), want), "opacity {opacity}: {:?} vs the page's {want:?}", centre(&cmyk));
            assert!(!near(centre(&rgb), want), "opacity {opacity}: an RGB document shows the Gray fill another way");
            let (rgb_paints, cmyk_paints) = (Paints::of(&rgb), Paints::of(&cmyk));
            let one = std::slice::from_ref(&g);
            let hash = |paints: Paints| look_hash(paints, paints.brush_hash(one), paints.ink_hash(one), &g);
            assert_ne!(hash(rgb_paints), hash(cmyk_paints));
        }
    }

    /// A style's thumbnail shows a gradient between two of the document's spot inks as the document's page does, in the
    /// style's own fill and in the art of its pattern, and is made again when a swatch becomes a spot ink or the Spot
    /// Colors option changes.
    #[test]
    fn a_style_thumbnail_prints_two_spot_inks_over_each_other() {
        let look = ThumbLook::of(&app(), Preview::Square);
        let [warm, ink, duo] = duotone("Duo");
        let style = |name: &str, fill: Paint| GraphicStyle::new(name, Appearance::basic(fill, Paint::None, 0.0));
        let gradient = style("Gradient", duo.paint);
        let tile = Node::path(NodeId(1), shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)), gradient.appearance.clone());
        let fade = PatternDef::new("Fade", vec![Arc::new(tile)]);
        let pattern = style("Pattern", vectorcraft_doc::pattern::pattern_paint("Fade"));
        let document = |mode: ColorMode, spot: bool| {
            let mut d = Document::new_with_mode(100.0, 100.0, mode);
            d.patterns.push(fade.clone());
            d.swatches.extend([warm.clone(), Swatch { spot, ..ink.clone() }]);
            d
        };

        // Eight-bit colors across the middle of the preview square, clear of its edges.
        let shown = |d: &Document, g: &GraphicStyle| -> Vec<[u8; 4]> {
            let img = render(Paints::of(d), g, look, 40).unwrap();
            (12..28).map(|x| img.pixels[20 * img.size[0] + x].to_array()).collect()
        };
        for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
            let d = document(mode, true);
            for g in [&gradient, &pattern] {
                let mut page = d.clone();
                let square = Node::path(page.alloc_id(), shapes::rectangle(craft_geom::Rect::new(22.0, 22.0, 78.0, 78.0)), Appearance::default());
                let layer = page.layers[0].id;
                page.insert(Some(layer), 0, styled_node(&square, g, false)).unwrap();
                let page_rect = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
                let image = vectorcraft_render::Renderer::new().render_region(&page, page_rect, 0.4, true);
                let want: Vec<_> = (12..28).map(|x| image.pixel(x, 20)).collect();
                let got = shown(&d, g);
                let near = got.iter().flatten().zip(want.iter().flatten()).all(|(a, b)| a.abs_diff(*b) <= 1);
                assert!(near, "{} in {mode:?}: {got:?} against the page's {want:?}", g.name);
            }
        }
        // Neither ink nor an even mix of the two has any blue; where half of each covers the page, a quarter of the blue
        // light is left.
        let bluest = |spot: bool, g: &GraphicStyle| shown(&document(ColorMode::Rgb, spot), g).iter().map(|c| c[2]).max().unwrap();
        for g in [&gradient, &pattern] {
            assert!(bluest(true, g) >= 32, "{} between two spot inks", g.name);
            assert!(bluest(false, g) < 8, "{} with a process color", g.name);
        }

        let hash = |d: &Document, g: &GraphicStyle| {
            let (paints, one) = (Paints::of(d), std::slice::from_ref(g));
            look_hash(paints, paints.brush_hash(one), paints.ink_hash(one), g)
        };
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        stroke.brush = Some("Nib".into());
        let brushed = GraphicStyle::new("Brushed", Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() });
        let (spot, process) = (document(ColorMode::Rgb, true), document(ColorMode::Rgb, false));
        let mut cmyk_values = spot.clone();
        cmyk_values.spot_use_lab = false;
        for g in [&gradient, &pattern, &brushed] {
            assert_ne!(hash(&spot, g), hash(&process, g), "{} follows the swatch's spot flag", g.name);
            assert_ne!(hash(&spot, g), hash(&cmyk_values, g), "{} follows the Spot Colors option", g.name);
        }
        let plain = style("Plain", Paint::solid(Color::BLACK));
        assert_eq!(hash(&spot, &plain), hash(&process, &plain), "a style that mixes no inks keeps its thumbnail");
    }

    /// A style with no fill and no stroke shows its thumbnail on the preview square or on type,
    /// outlined in black and filled with white, under a red slash; so does a style whose rows paint
    /// None, and one with only effects, whose effects still show. The large preview on the selected
    /// object shows the same.
    #[test]
    fn a_style_with_no_fill_and_no_stroke_shows_an_outlined_shape_and_a_red_slash() {
        let app = app();
        let d = app.session.active().unwrap().doc.clone();
        let image = |app: &VectorcraftApp, g: &GraphicStyle, preview: Preview| render(Paints::of(&d), g, ThumbLook::of(app, preview), 40).unwrap();
        let px = |img: &egui::ColorImage, x: usize, y: usize| img.pixels[y * img.size[0] + x];
        let empty = GraphicStyle::new("Empty", Appearance::default());
        let nones = GraphicStyle::new("Nones", Appearance::basic(Paint::None, Paint::None, 1.0));
        for g in [&empty, &nones] {
            let img = image(&app, g, Preview::Square);
            // The square spans 8.8 to 31.2 pixels: a black edge, white inside, red in the middle.
            assert!(red(px(&img, 20, 20)), "{}: {:?}", g.name, px(&img, 20, 20));
            assert!((7..=10).any(|x| dark(px(&img, x, 20))), "{}: the left edge is black", g.name);
            assert_eq!(px(&img, 13, 13), Color32::WHITE, "{}", g.name);
            assert_eq!(px(&img, 2, 2), Color32::WHITE, "{}", g.name);
            assert!(!red(px(&img, 13, 13)) && !red(px(&img, 27, 27)));
        }
        // On type: the slash over the outlined characters.
        let img = image(&app, &empty, Preview::Text);
        assert!(red(px(&img, 20, 20)));
        assert!(img.pixels.iter().any(|c| dark(*c)), "the characters are outlined in black");
        // Effects still show: a drop shadow 10 points down and right of the square.
        let shadow = vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({"x": 10, "y": 10, "blur": 0}), visible: true };
        let effects = GraphicStyle::new("Shadow", Appearance { effects: vec![shadow], ..Appearance::default() });
        let img = image(&app, &effects, Preview::Square);
        assert!(red(px(&img, 20, 20)));
        assert_ne!(px(&img, 33, 33), Color32::WHITE, "the shadow shows below the square");
        // The large preview on the selected rectangle.
        let st = app.session.active().unwrap();
        let n = st.doc.node(st.selection.objects[0]).unwrap();
        crate::canvas::clear_handed_over();
        let img = render_object(&app, &st.doc, n, &empty, 60).unwrap();
        crate::canvas::assert_handed_over(&img, "the large preview with the slash");
        assert!(red(px(&img, 30, 30)));
        assert!(dark(px(&img, 1, 30)), "{:?}", px(&img, 1, 30));
        assert_eq!(px(&img, 10, 10), Color32::WHITE);
        // A style that paints keeps its own look there, without the slash.
        let blue = GraphicStyle::new("Blue", Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 1.0));
        crate::canvas::clear_handed_over();
        let img = render_object(&app, &st.doc, n, &blue, 60).unwrap();
        crate::canvas::assert_handed_over(&img, "the large preview");
        assert_eq!(px(&img, 30, 30), Color32::from_rgb(0, 0, 255));
    }

    /// The white fill of a style with no fill and no stroke paints above type's characters even
    /// when the style puts its Characters row above some of its rows and Override Character Color
    /// is off: the type preview looks the same as for the style without that row order.
    #[test]
    fn the_white_fill_of_a_style_with_no_paint_covers_the_characters_whatever_its_contents_row() {
        let mut app = app();
        app.session.prefs.override_char_color = false;
        let d = app.session.active().unwrap().doc.clone();
        let image = |g: &GraphicStyle| render(Paints::of(&d), g, ThumbLook::of(&app, Preview::Text), 40).unwrap();
        let plain = GraphicStyle::new("Nones", Appearance::basic(Paint::None, Paint::None, 1.0));
        let mut above = plain.clone();
        above.appearance.set_contents_at(1);
        assert_eq!(above.appearance.contents_index, Some(1));
        assert!(paints_nothing(&above));
        assert!(image(&above).pixels == image(&plain).pixels, "the characters' own fill shows through the white fill");
    }

    /// A style with only a fill, or only a stroke, shows its own paint; a hidden fill or one with
    /// zero opacity still counts as a fill, so its thumbnail shows no slash.
    #[test]
    fn a_fill_or_a_stroke_alone_or_a_hidden_fill_shows_no_slash() {
        let app = app();
        let d = app.session.active().unwrap().doc.clone();
        let image = |g: &GraphicStyle| render(Paints::of(&d), g, ThumbLook::of(&app, Preview::Square), 40).unwrap();
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let fill = GraphicStyle::new("Fill", Appearance::basic(blue.clone(), Paint::None, 1.0));
        let stroke = GraphicStyle::new("Stroke", Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.0, 0.6, 0.0)), 4.0));
        let mut hidden = GraphicStyle::new("Hidden", Appearance::basic(blue.clone(), Paint::None, 1.0));
        if let Some(f) = hidden.appearance.fill_mut() {
            f.visible = false;
        }
        let mut clear = GraphicStyle::new("Clear", Appearance::basic(blue, Paint::None, 1.0));
        if let Some(f) = clear.appearance.fill_mut() {
            f.opacity = 0.0;
        }
        for g in [&fill, &stroke, &hidden, &clear] {
            assert!(!paints_nothing(g), "{}", g.name);
            assert!(!image(g).pixels.iter().any(|c| red(*c)), "{} shows no slash", g.name);
        }
        assert_eq!(image(&fill).pixels[20 * 40 + 20], Color32::from_rgb(0, 0, 255));
        assert_eq!(image(&hidden).pixels[20 * 40 + 20], Color32::WHITE);
        // The stroke covers x 8 to 9.6 on the left side of the square, and the square has no fill.
        let stroked = image(&stroke);
        let edge = stroked.pixels[20 * 40 + 8];
        assert!(edge.g() > 100 && edge.r() < 60 && edge.b() < 60, "the stroke shows: {edge:?}");
        assert_eq!(stroked.pixels[20 * 40 + 20], Color32::WHITE);
    }

    /// Merge opens the options dialog; a reorder runs `graphicStyle.move`.
    #[test]
    fn merge_asks_for_a_name_and_a_reorder_moves_styles() {
        let mut app = app();
        let n0 = names(&app);
        select(&mut app, vec![n0[1].clone(), n0[2].clone()]);
        run(&mut app, "ui.graphicStyles.merge", &Value::Null).unwrap();
        let id = open_dialog(&app, graphic_style_options::KIND).expect("Merge asks for the name");
        answer_dialog(&mut app, id, &[("name", json!("Both"))], false);
        // The options dialog holds its OK: the pump runs it, and the next OK closes the dialog.
        let ctx = app.ui_ctx.clone().unwrap();
        for _ in 0..2 {
            app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id));
            crate::dialogs::host::pump(&mut app, &ctx);
        }
        let d = doc(&app);
        let (a, b, both) = (d.graphic_style(&n0[1]).unwrap(), d.graphic_style(&n0[2]).unwrap(), d.graphic_style("Both").unwrap());
        assert_eq!(both.appearance.items.len(), a.appearance.items.len() + b.appearance.items.len());
        assert!(app.run("ui.mergeGraphicStyles", json!({"names": [n0[1]]})).is_err());
        // PLAN: assumed `EditEvent::set(Mixed::Same(before), after, name, None)` as the browser builds it.
        let mv = ReorderMove { key: "Both".to_string(), keys: vec!["Both".to_string()], to: 0, copy: false, parent: None };
        let edit = EditEvent::set(craft::behavior::Mixed::Same(mv.clone()), mv, std::sync::Arc::from("Move"), None);
        on_event(&mut app, PresetEvent::Reorder(edit), false);
        assert_eq!(names(&app)[0], "Both");
    }

    /// Styles dropped on the footer's New duplicate at the end, a highlighted style carrying the others.
    #[test]
    fn a_style_dropped_on_new_graphic_style_is_duplicated_at_the_end() {
        let mut app = app();
        let n = names(&app);
        select(&mut app, vec![n[3].clone(), n[0].clone()]);
        footer_drop(&mut app, AT_NEW, &n[3], false);
        assert_eq!(names(&app)[n.len()..], [format!("{} copy", n[0]), format!("{} copy", n[3])]);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(names(&app), n, "one undo step");
        // A style that is not highlighted is copied alone.
        footer_drop(&mut app, AT_NEW, &n[2], false);
        assert_eq!(names(&app)[n.len()..], [format!("{} copy", n[2])]);
    }

    /// Delete takes the drop and asks; with Alt it deletes at once.
    #[test]
    fn a_style_dropped_on_delete_graphic_style_is_deleted_as_the_button_deletes() {
        let mut app = app();
        app.run("graphicStyle.new", json!({"name": "Mine"})).unwrap();
        let n = names(&app);
        footer_drop(&mut app, AT_DELETE, "Mine", false);
        assert_eq!(names(&app), n);
        assert!(asks_delete(&app));
        answer_dialog(&mut app, dialog_id(confirm::KIND), &[], true);
        assert!(!names(&app).iter().any(|s| s == "Mine"));
        app.run("edit.undo", json!({})).unwrap();
        footer_drop(&mut app, AT_DELETE, "Mine", true);
        assert!(!names(&app).iter().any(|s| s == "Mine") && confirm::open_question(&app).is_none());
    }

    /// Art or an appearance dropped on a style with Alt replaces that style; not when the object already links it.
    #[test]
    fn art_or_an_appearance_dropped_on_a_style_with_alt_replaces_that_style() {
        let mut app = app();
        let rect = doc(&app).layers[0].children().unwrap()[0].id;
        app.run("paint.setFill", json!({"color": "#ff0000", "ids": [rect.0]})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Red", "id": rect.0})).unwrap();
        app.run("shape.ellipse", json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap();
        let oval = app.session.active().unwrap().selection.objects[0];
        app.run("paint.setFill", json!({"color": "#00ff00", "ids": [oval.0]})).unwrap();
        let (red, green) = (doc(&app).graphic_style("Red").unwrap().appearance.fill_paint(), doc(&app).node(oval).unwrap().appearance.fill_paint());
        let n = names(&app);
        let st = app.session.active().unwrap();
        let (document, reverts) = (st.uid, st.reverts);
        for payload in [PanelDrag::Art { document, reverts, ids: vec![oval] }, PanelDrag::Appearance { document, reverts, source: oval }] {
            drop_on(&mut app, Some("Red"), dropped_object(&payload, document, reverts), None, true);
            let d = doc(&app);
            assert_eq!(d.graphic_style("Red").unwrap().appearance.fill_paint(), green);
            assert_eq!(d.node(oval).unwrap().extras().graphic_style, d.graphic_style("Red").map(|g| g.id));
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(doc(&app).graphic_style("Red").unwrap().appearance.fill_paint(), red);
        }
        // Without Alt it makes a new style.
        drop_on(&mut app, Some("Red"), Some(oval), None, false);
        assert_eq!(names(&app).len(), n.len() + 1);
        app.run("edit.undo", json!({})).unwrap();
        // The rectangle is linked to Red with its look: nothing changes.
        let steps = app.session.doc().unwrap().history.undo.len();
        drop_on(&mut app, Some("Red"), Some(rect), None, true);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps);
    }

    #[test]
    fn graphic_styles_accepts_artwork_only_from_its_document() {
        use crate::tests::panel_harness::Panel as PanelHarness;
        use craft::ui::contract::ShowCollection as _;
        use craft::ui::list::{List, ListRow};
        use craft::ui::runtime::drag;

        fn with_artwork(app: &mut VectorcraftApp, ui: &mut Ui) {
            let st = app.session.active().unwrap();
            let payload = PanelDrag::Art { document: st.uid, reverts: st.reverts, ids: st.selection.objects.clone() };
            ui.allocate_ui(egui::vec2(ui.available_width(), 80.0), |ui| {
                let keys = craft::behavior::keyed(&[0_usize], |key: &usize| *key);
                List::<usize>::new("Artwork")
                    .drag_payload(move |_: &ListDrag<usize>| Some(payload.clone()))
                    .show_items(ui, &keys, &mut |_, _| ListRow::new("Dragged artwork"));
            });
            show(app, ui);
        }

        let mut app = app();
        app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
        let source = app.session.active().unwrap().uid;
        let first = app.session.active().unwrap().selection.objects[0];
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 25, "y": 25, "width": 55, "height": 55})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
        let second = app.session.active().unwrap().selection.objects[0];
        assert_eq!(first, second, "the two documents have different artwork with the same local ID");
        let before = names(&app);
        assert!(app.session.set_active(0));

        let mut p = PanelHarness::new(app, with_artwork);
        let from = p.rect("Dragged artwork").center();
        let to = p.rect("Drop Target").center();
        p.drag_hold_role("Dragged artwork", craft::ui::contract::Role::LIST_ITEM, to - from);
        assert!(drag::mark(p.ctx()).is_some(), "Graphic Styles accepts the artwork before switching documents");
        assert!(p.app().session.set_active(1));
        p.frame();
        let carried = drag::active::<PanelDrag>(p.ctx());
        assert!(matches!(carried.as_deref(), Some(PanelDrag::Art { document, .. }) if *document == source));
        assert!(drag::mark(p.ctx()).is_none(), "Graphic Styles withdraws the drop indicator when the artwork is foreign");
        p.release();
        assert_eq!(names(&p.app()), before, "the foreign drop creates no style from the active document's same-ID artwork");

        p.drag("Dragged artwork", "Drop Target", egui::Modifiers::NONE);
        assert_eq!(names(&p.app()).len(), before.len() + 1, "a same-document drop still makes a style");
    }

    #[test]
    fn graphic_styles_rejects_a_foreign_appearance_after_next_document() {
        use crate::tests::panel_harness::Panel as PanelHarness;
        use craft::ui::contract::ShowCollection as _;
        use craft::ui::list::{List, ListRow};
        use craft::ui::runtime::drag;

        fn with_appearance(app: &mut VectorcraftApp, ui: &mut Ui) {
            let st = app.session.active().unwrap();
            let source = st.selection.objects.first().copied();
            let (document, reverts) = (st.uid, st.reverts);
            ui.allocate_ui(egui::vec2(ui.available_width(), 80.0), |ui| {
                let keys = craft::behavior::keyed(&[0_usize], |key: &usize| *key);
                List::<usize>::new("Appearance source")
                    .drag_payload(move |_: &ListDrag<usize>| source.map(|source| PanelDrag::Appearance { document, reverts, source }))
                    .show_items(ui, &keys, &mut |_, _| ListRow::new("Dragged appearance"));
            });
            show(app, ui);
        }

        let mut app = app();
        app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
        let first = app.session.active().unwrap();
        let (source_document, source_reverts, source_object) = (first.uid, first.reverts, first.selection.objects[0]);
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 50, "height": 50})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
        let second = app.session.active().unwrap();
        assert_eq!(source_object, second.selection.objects[0], "both documents have distinct objects with the same local ID");
        let target_document = second.uid;
        let before = names(&app);
        assert!(app.session.set_active(0));

        let mut p = PanelHarness::new(app, with_appearance);
        let from = p.rect("Dragged appearance").center();
        let to = p.rect("Drop Target").center();
        p.drag_hold_role("Dragged appearance", craft::ui::contract::Role::LIST_ITEM, to - from);
        assert!(drag::mark(p.ctx()).is_some());
        p.key(egui::Key::F6, egui::Modifiers::COMMAND);
        assert_eq!(p.app().session.active().unwrap().uid, target_document, "Next Document switches tabs during the drag");
        let carried = drag::active::<PanelDrag>(p.ctx());
        let foreign = PanelDrag::Appearance { document: source_document, reverts: source_reverts, source: source_object };
        assert_eq!(carried.as_deref(), Some(&foreign));
        assert!(drag::mark(p.ctx()).is_none(), "the target withdraws its drop indicator for the foreign appearance");
        p.release();
        assert_eq!(names(&p.app()), before, "the foreign drop creates no style from the current document's same-ID object");

        p.drag("Dragged appearance", "Drop Target", egui::Modifiers::NONE);
        assert_eq!(names(&p.app()).len(), before.len() + 1, "a same-document appearance still makes a style");
    }

    /// The Appearance panel's thumbnail held across File › Revert makes no style of the restored object with the same
    /// ID; a thumbnail drag started after the revert still makes one.
    #[test]
    fn graphic_styles_rejects_an_appearance_carried_across_file_revert() {
        use crate::tests::panel_harness::Panel as PanelHarness;
        use craft::ui::runtime::drag;

        fn appearance_and_styles(app: &mut VectorcraftApp, ui: &mut Ui) {
            egui::Panel::top("appearance").exact_size(240.0).show(ui, |ui| crate::panels::appearance::show(app, ui));
            show(app, ui);
        }

        let mut app = app();
        let rect = app.session.active().unwrap().selection.objects[0];
        app.run("paint.setFill", json!({"color": "#ff0000", "ids": [rect.0]})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
        app.run("select.set", json!({"ids": [rect.0]})).unwrap();
        let folder = vectorcraft_testkit::TempDir::new("graphic-styles-appearance-revert");
        let path = folder.join("drawing.vectorcraft");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
        app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
        app.run("shape.ellipse", json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [rect.0]})).unwrap();
        let before = names(&app);

        let mut p = PanelHarness::new(app, appearance_and_styles);
        let hold = |p: &mut PanelHarness| {
            // The thumbnail is the first part of the object row, after the empty disclosure column that lines the row's
            // label up with the Stroke and Fill labels.
            let row = p.rect("Rectangle: Drop Target");
            let (from, to) = (row.left_center() + egui::vec2(34.0, 0.0), p.rect("Drop Target").center());
            p.drag_hold_between(from, to);
            let carried = drag::active::<PanelDrag>(p.ctx());
            assert!(
                matches!(carried.as_deref(), Some(PanelDrag::Appearance { source, .. }) if *source == rect),
                "the thumbnail drags the appearance"
            );
        };
        hold(&mut p);
        assert!(drag::mark(p.ctx()).is_some(), "Graphic Styles takes an appearance from the current contents");
        let opening = {
            let app = p.app();
            let st = app.session.active().unwrap();
            (st.uid, st.reverts)
        };
        p.app().run("file.revert", json!({"confirmed": true})).unwrap();
        p.frame();
        {
            let app = p.app();
            let st = app.session.active().unwrap();
            assert_eq!((st.uid, st.reverts), (opening.0, opening.1 + 1));
            assert!(st.doc.node(rect).is_some(), "the restored object keeps the same ID");
        }
        assert!(drag::active::<PanelDrag>(p.ctx()).is_some(), "the revert leaves the drag held");
        assert!(drag::mark(p.ctx()).is_none(), "Graphic Styles refuses an appearance carried from before the revert");
        p.release();
        assert_eq!(names(&p.app()), before, "the stale drop makes no style of the restored object");

        p.app().run("select.set", json!({"ids": [rect.0]})).unwrap();
        p.frame();
        hold(&mut p);
        p.release();
        assert_eq!(names(&p.app()).len(), before.len() + 1, "a thumbnail drag started after the revert still makes a style");
    }

    /// A style of the list held across File › Revert and released on New Graphic Style duplicates no style of the
    /// restored contents; the same drag started after the revert still duplicates it.
    #[test]
    fn a_style_held_across_file_revert_is_not_dropped_on_the_footer() {
        use crate::tests::panel_harness::Panel as PanelHarness;
        use craft::ui::runtime::drag;

        let mut app = app();
        app.run("graphicStyle.new", json!({"name": "Held"})).unwrap();
        let folder = vectorcraft_testkit::TempDir::new("graphic-styles-footer-revert");
        let path = folder.join("drawing.vectorcraft");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
        app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
        app.run("shape.ellipse", json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap();

        let mut p = PanelHarness::new(app, show);
        let hold = |p: &mut PanelHarness| {
            let (from, to) = (p.rect("Held").center(), p.rect("New Graphic Style (Alt-click to name it)").center());
            p.drag_hold_between(from, to);
        };
        hold(&mut p);
        assert!(drag::mark(p.ctx()).is_some(), "New Graphic Style takes a style of the current contents");
        p.app().run("file.revert", json!({"confirmed": true})).unwrap();
        p.frame();
        let before = names(&p.app());
        assert!(drag::mark(p.ctx()).is_none(), "New Graphic Style refuses a style of the contents File › Revert replaced");
        p.release();
        assert_eq!(names(&p.app()), before, "the stale drop duplicates nothing");

        hold(&mut p);
        p.release();
        assert_eq!(names(&p.app()).len(), before.len() + 1, "a drag started after the revert still duplicates the style");
    }

    /// A style dropped on another with Alt takes that style's look; on itself it does nothing.
    #[test]
    fn a_style_dropped_on_another_with_alt_replaces_that_style() {
        let mut app = app();
        let rect = doc(&app).layers[0].children().unwrap()[0].id;
        app.run("paint.setFill", json!({"color": "#ff0000", "ids": [rect.0]})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Red", "id": rect.0})).unwrap();
        app.run("paint.setFill", json!({"color": "#00ff00", "ids": [rect.0]})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Green", "id": rect.0})).unwrap();
        let green = doc(&app).graphic_style("Green").unwrap().clone();
        drop_on(&mut app, Some("Red"), None, Some("Green"), true);
        let d = doc(&app);
        assert_eq!(d.graphic_style("Red").unwrap().appearance, green.appearance);
        assert_eq!(d.graphic_style("Green").unwrap(), &green, "Green stays as it was");
        app.run("edit.undo", json!({})).unwrap();
        let steps = app.session.doc().unwrap().history.undo.len();
        drop_on(&mut app, Some("Red"), None, Some("Red"), true);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), steps);
    }

    /// A plain pick applies the style and the Styler follows the selection; the range is the browser's.
    #[test]
    fn a_plain_pick_applies_the_style_and_shift_or_cmd_apply_nothing() {
        let mut app = app();
        let n = names(&app);
        let linked = |app: &VectorcraftApp| app.session.selection_graphic_style().map(|(g, _)| g.name.clone());
        on_event(&mut app, PresetEvent::select(n[0].clone(), Mods::NONE), false);
        assert_eq!(linked(&app).as_ref(), Some(&n[0]));
        // The browser reports no `Select` for Shift or Cmd/Ctrl, so a multiple selection applies nothing.
        select(&mut app, n[..3].to_vec());
        assert_eq!(linked(&app).as_ref(), Some(&n[0]));
        assert_eq!(selected(&app), n[..3]);
    }

    /// The Symbol Styler takes the lead style the panel selects, keeps it while other styles stay selected
    /// without a lead, and has no style once the panel selects none.
    #[test]
    fn the_symbol_styler_follows_the_panel_selection_and_clears_with_it() {
        let mut app = app();
        let n = names(&app);
        let style = |app: &VectorcraftApp| app.session.tool_options_of("symbolStyler")["style"].clone();
        let follow = |app: &mut VectorcraftApp, next: Selection<StyleKey>| {
            let before = std::mem::replace(&mut app.ui.graphic_styles_panel.selection, next);
            follow_symbolism_style(app, &before);
        };
        follow(&mut app, Selection::new(vec![n[1].clone()], Some(n[1].clone()), Some(n[1].clone())));
        assert_eq!(style(&app), json!(n[1]));
        follow(&mut app, Selection::new(vec![n[1].clone(), n[2].clone()], None, None));
        assert_eq!(style(&app), json!(n[1]), "a selection without a lead keeps the style");
        follow(&mut app, Selection::new(Vec::<String>::new(), None, None));
        assert_eq!(style(&app), Value::Null, "no style selected, no style");
        // The panel menu's commands change the selection outside the panel's own list.
        duplicate(&mut app, &n[1..2]);
        assert_eq!(selected(&app), [format!("{} copy", n[1])]);
        assert_eq!(style(&app), json!(format!("{} copy", n[1])), "the highlighted copy");
    }

    /// At start the panel has no style selected, so the style the last session saved is not restored: the Symbol
    /// Styler and the Symbol Sprayer start with none. The brush they share is.
    #[test]
    fn a_restart_leaves_the_symbolism_tools_without_a_style() {
        let mut last = app();
        let style = names(&last)[1].clone();
        last.run("tool.setOption", json!({"tool": "symbolStyler", "values": {"style": style, "diameter": 120}})).unwrap();
        crate::prefs_dialog::snapshot(&mut last);
        let mut next = app();
        next.ui.engine_prefs = last.ui.engine_prefs.clone();
        crate::prefs_dialog::restore(&mut next);
        assert!(selected(&next).is_empty(), "the panel starts with nothing selected");
        for tool in ["symbolStyler", "symbolSprayer"] {
            let options = next.session.tool_options_of(tool);
            assert_eq!(options["style"], Value::Null, "{tool}");
            assert_eq!(options["diameter"].as_f64(), Some(120.0), "{tool}");
        }
    }

    /// The context menu's rows run their commands; Duplicate acts on the whole selection.
    #[test]
    fn the_row_menu_extras_run_their_commands() {
        let mut app = app();
        app.run("graphicStyle.new", json!({"name": "Style A"})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Style B"})).unwrap();
        select(&mut app, vec!["Style A".into(), "Style B".into()]);
        context_command(&mut app, "Style A", "duplicate");
        assert!(names(&app).contains(&"Style A copy".to_string()) && names(&app).contains(&"Style B copy".to_string()));
        context_command(&mut app, "Style A", "options");
        assert!(open_dialog(&app, graphic_style_options::KIND).is_some());
    }

    /// Default's protections: no Options, no Delete; Merge needs two or more styles.
    #[test]
    fn right_click_context_menu_default_style_disables_options_and_delete() {
        let mut app = app();
        select(&mut app, vec![DEFAULT_GRAPHIC_STYLE.to_string()]);
        let state = |app: &VectorcraftApp, id: &str| {
            let mut states = CommandStates::new();
            menu_states(app, &mut states);
            states.get(&CommandRef::new(id)).map(CommandState::is_enabled)
        };
        assert_eq!(state(&app, "ui.graphicStyles.options"), Some(false), "Options disabled on Default Graphic Style");
        assert_eq!(state(&app, "ui.graphicStyles.delete"), Some(false), "Delete disabled on Default Graphic Style");
        assert_eq!(state(&app, "ui.graphicStyles.duplicate"), Some(true));
        assert_eq!(state(&app, "ui.graphicStyles.merge"), Some(false));
        let n = names(&app);
        select(&mut app, n[..2].to_vec());
        assert_eq!(state(&app, "ui.graphicStyles.merge"), Some(true));
    }

    /// A rename left open in one document does not open in another document that has a style of the same name, and
    /// Enter there renames nothing.
    #[test]
    fn a_rename_left_open_does_not_carry_over_to_another_document() {
        use crate::tests::panel_harness::Panel;
        use egui::{Key, Modifiers};
        let mut app = app();
        app.session.execute("graphicStyle.new", &json!({"name": "Mine"})).unwrap();
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        app.session.execute("graphicStyle.new", &json!({"name": "Mine"})).unwrap();
        app.ui.graphic_styles_view = View::SmallList;
        app.run("window.previousDocument", json!({})).unwrap();
        let first = app.session.active().unwrap().uid;
        let mut panel = Panel::new(app, show);
        panel.click("Mine");
        panel.key(Key::F2, Modifiers::NONE);
        panel.type_text("X");
        assert!(panel.shows_value("X"), "the rename field is open in the first document");
        panel.app().run("window.nextDocument", json!({})).unwrap();
        assert_ne!(panel.app().session.active().unwrap().uid, first, "the second document is active");
        panel.frame();
        panel.type_text("Y");
        panel.key(Key::Enter, Modifiers::NONE);
        let app = panel.app();
        let names: Vec<Vec<String>> =
            app.session.documents().iter().map(|st| st.doc.graphic_styles.iter().map(|g| g.name.clone()).collect()).collect();
        let kept = names.iter().filter(|n| n.iter().any(|g| g == "Mine")).count();
        assert_eq!(kept, 2, "both documents keep their style named Mine: {names:?}");
    }

    /// The panel in `view`, on a document whose last style is Mine.
    fn panel_in(view: View) -> crate::tests::panel_harness::Panel {
        let mut app = app();
        app.session.execute("graphicStyle.new", &json!({"name": "Mine"})).unwrap();
        app.ui.graphic_styles_view = view;
        crate::tests::panel_harness::Panel::new(app, show)
    }

    /// Answers the open Graphic Style Options with the name Renamed.
    fn rename_in_options(app: &mut VectorcraftApp) {
        let dialog = open_dialog(app, graphic_style_options::KIND).expect("Graphic Style Options is open");
        answer_dialog(app, dialog, &[("name", json!("Renamed"))], true);
    }

    /// In Thumbnail View F2 opens Graphic Style Options and no field in the tile; its OK renames the style.
    #[test]
    fn f2_in_thumbnail_view_renames_in_graphic_style_options() {
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};
        let mut panel = panel_in(View::Thumbnail);
        panel.click("Mine");
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.key(Key::F2, Modifiers::NONE);
        assert!(!panel.shows_role("Mine", Role::TEXT_INPUT) && !panel.shows_value("Mine"), "no field opens in the tile");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps, "opening the dialog records no undo step");
        let mut app = panel.app();
        assert_eq!(open_dialogs(&app).len(), 1, "one press opens one dialog");
        rename_in_options(&mut app);
        let names = names(&app);
        assert!(names.last().is_some_and(|n| n == "Renamed") && !names.iter().any(|n| n == "Mine"), "{names:?}");
    }

    /// The arrows move the keyboard cursor and leave the selection, and F2 renames the style at the cursor. The
    /// Default Graphic Style keeps its name.
    #[test]
    fn f2_in_thumbnail_view_renames_the_style_at_the_cursor() {
        use egui::{Key, Modifiers};
        let mut panel = panel_in(View::Thumbnail);
        let before = names(&panel.app());
        panel.click("Mine");
        panel.key(Key::ArrowLeft, Modifiers::NONE);
        assert_eq!(selected(&panel.app()), ["Mine"], "the arrow selects nothing");
        panel.key(Key::F2, Modifiers::NONE);
        rename_in_options(&mut panel.app());
        let mut renamed = before;
        let at = renamed.len() - 2;
        renamed[at] = "Renamed".into();
        assert_eq!(names(&panel.app()), renamed);

        let mut panel = panel_in(View::Thumbnail);
        panel.click(DEFAULT_GRAPHIC_STYLE);
        panel.key(Key::F2, Modifiers::NONE);
        assert!(open_dialogs(&panel.app()).is_empty(), "the Default Graphic Style is not renamed");
    }

    /// In Thumbnail View the context menu's Rename… opens Graphic Style Options and its Delete asks as the button does;
    /// neither takes the Default Graphic Style.
    #[test]
    fn the_thumbnail_menu_renames_in_graphic_style_options_and_deletes() {
        let mut panel = panel_in(View::Thumbnail);
        panel.secondary_click("Mine");
        panel.click_menu_item("Rename…");
        rename_in_options(&mut panel.app());
        assert!(names(&panel.app()).iter().any(|n| n == "Renamed"));

        panel.secondary_click("Renamed");
        panel.click_menu_item("Delete");
        assert!(names(&panel.app()).iter().any(|n| n == "Renamed"), "nothing goes before OK");
        answer_dialog(&mut panel.app(), dialog_id(confirm::KIND), &[], true);
        assert!(!names(&panel.app()).iter().any(|n| n == "Renamed"));

        panel.secondary_click(DEFAULT_GRAPHIC_STYLE);
        assert!(!panel.menu_item_enabled("Rename…") && !panel.menu_item_enabled("Delete"));
    }

    /// In a list view the name is renamed in its row, with no dialog.
    #[test]
    fn f2_in_a_list_view_renames_in_the_row() {
        use egui::{Key, Modifiers};
        let mut panel = panel_in(View::SmallList);
        panel.click("Mine");
        panel.key(Key::F2, Modifiers::NONE);
        assert!(open_dialogs(&panel.app()).is_empty(), "no dialog opens");
        panel.type_text("Renamed");
        panel.key(Key::Enter, Modifiers::NONE);
        assert!(names(&panel.app()).last().is_some_and(|n| n == "Renamed"));
    }

    /// A rename open in a row does not move into the style's tile when the view changes to Thumbnail View.
    #[test]
    fn a_rename_open_in_a_list_view_does_not_move_into_a_tile() {
        use egui::{Key, Modifiers};
        let mut panel = panel_in(View::SmallList);
        panel.click("Mine");
        panel.key(Key::F2, Modifiers::NONE);
        panel.type_text("Draft");
        assert!(panel.shows_value("Draft"), "the rename field is open in the row");
        panel.app().run("ui.panelView", json!({"panel": "graphicStyles", "view": "thumbnail"})).unwrap();
        panel.frame();
        assert!(panel.shows("Mine") && !panel.shows_value("Draft"), "the tile holds no field");
    }

    /// The New and Delete buttons name what an Alt-click does, and an Alt-click does it: New asks for a name, Delete
    /// deletes without asking.
    #[test]
    fn the_new_and_delete_buttons_name_their_alt_click() {
        use crate::tests::panel_harness::Panel;
        use egui::Modifiers;
        let mut panel = Panel::new(app(), show);
        panel.click_with("New Graphic Style (Alt-click to name it)", Modifiers::ALT);
        assert!(open_dialog(&panel.app(), graphic_style_options::KIND).is_some(), "Alt-click on New asks for a name");
        let mut app = app();
        app.session.execute("graphicStyle.new", &json!({"name": "Mine"})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.click("Mine");
        panel.click_with("Delete Graphic Style (Alt-click: without asking)", Modifiers::ALT);
        let app = panel.app();
        assert!(!names(&app).iter().any(|s| s == "Mine") && confirm::open_question(&app).is_none(), "Alt-click on Delete deletes at once");
    }
}
