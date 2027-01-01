//! Show Sample in Composite Fonts: the font picked set in a line of sample text, with lines that
//! mark its ICF box, em box, baseline, cap height, highest ascent and lowest descent, highest
//! ascender and x-height, each shown or hidden by its button, at the size Zoom picks.
//!
//! The sample text, the zoom steps, the size at 100% and what each line measures are VectorCraft's
//! own: the em box and ICF box are those of the face of the part that sets the sample's first Kanji
//! (the Kanji part, or a custom set that holds that character)
//! ([`vectorcraft_text::FontFace::ideographic_centre`], [`vectorcraft_text::FontFace::icf_margins`]),
//! the cap height and x-height those of the face the Roman letters are drawn in, Max Ascent/Descent
//! the highest ascent and lowest descent among the faces the sample is drawn in (fallback faces
//! included), and Max Ascender the top of the sample's tallest glyph. Each takes its part's size,
//! baseline and vertical scale.
//!
//! Behavior reference (public documentation):
//! <https://help.adobe.com/archive/en_US/illustrator/cs4/illustrator_cs4_help.pdf#page=352>,
//! <https://web.archive.org/web/20220911143322/https://helpx.adobe.com/pdf/cs6/illustrator_reference.pdf#page=348>.

use craft::behavior::ColumnWidth;
use craft::theme::Srgba;
use craft::ui::buttons::ToggleButton;
use craft::ui::choice::Swatch;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::whole_number;
use craft::ui::display::{Picture, PictureSize};
use craft::ui::form::Field;
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::pickers::Select;
use craft::ui::primitives::Revision;
use craft::ui::runtime::env::Env;
use craft::ui::style::StyleCx;
use craft_geom::kurbo::BezPath;
use craft_geom::{Affine, Point};
use egui::{Color32, Ui};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{CharClass, CharStyle, CompositeClass, CompositeFont, FontHeightReference, TextObject};
use vectorcraft_text::FontDb;

/// The text the sample sets: two Kanji, two kana, two punctuation marks, a symbol, Roman letters
/// with an ascender and a descender, and two numerals, then the first character of each custom set.
pub(super) const TEXT: &str = "永国あア、。※Agh12";

/// The Zoom menu's magnifications, in percent.
pub(super) const ZOOMS: [u64; 7] = [25, 50, 75, 100, 200, 400, 800];

/// The size the sample is set at with Zoom at 100%, in points.
const SIZE: f64 = 36.0;

/// How tall the sample is, in the points its text is set in. `Picture` shows it in a rect of this aspect.
const HEIGHT: f32 = 150.0;

/// How far the sample text starts from the left edge, in points.
const INSET: f64 = 12.0;

/// How wide the sample is, in the points its text is set in.
const WIDTH: f32 = 720.0;

/// The columns of the sample's area: the picture, and the marks with Zoom, each as wide as its content.
const BESIDE: &[ColumnWidth] = &[ColumnWidth::Content, ColumnWidth::Content];

/// The column of the sample's area in a room narrower than the picture: the marks and Zoom go under the picture, which
/// takes the width of the room.
const UNDER: &[ColumnWidth] = &[ColumnWidth::fill(1.0)];

/// The key the sample's picture is stored under; its revision says when the image changed.
const PICTURE_KEY: u64 = 0;

/// The name the sample lends the font under, so a name that is empty, being typed or shared with
/// another font still draws.
const NAME: &str = "VectorCraft Composite Sample";

/// A line Show Sample can mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// The box around the ideographic characters.
    IcfBox,
    /// The em box.
    EmBox,
    /// The baseline.
    Baseline,
    /// The height of the capital letters.
    CapHeight,
    /// The lowest descent and the highest ascent.
    AscentDescent,
    /// The top of the tallest glyph.
    Ascender,
    /// The height of the letter x.
    XHeight,
}

impl Mark {
    /// The marks, in the order their buttons show.
    pub const ALL: [Self; 7] = [Self::IcfBox, Self::EmBox, Self::Baseline, Self::CapHeight, Self::AscentDescent, Self::Ascender, Self::XHeight];

    /// The sample field that holds whether the mark shows.
    pub fn field(self) -> &'static str {
        match self {
            Self::IcfBox => "lineIcfBox",
            Self::EmBox => "lineEmBox",
            Self::Baseline => "lineBaseline",
            Self::CapHeight => "lineCapHeight",
            Self::AscentDescent => "lineAscentDescent",
            Self::Ascender => "lineAscender",
            Self::XHeight => "lineXHeight",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::IcfBox => tl!("ICF Box"),
            Self::EmBox => tl!("Em Box"),
            Self::Baseline => tl!("Baseline"),
            Self::CapHeight => tl!("Cap Height"),
            Self::AscentDescent => tl!("Max Ascent/Descent"),
            Self::Ascender => tl!("Max Ascender"),
            Self::XHeight => tl!("x-height"),
        }
    }

    /// Shown when the dialog opens: the em box, the ICF box and the baseline.
    pub(super) fn shown_at_first(self) -> bool {
        matches!(self, Self::IcfBox | Self::EmBox | Self::Baseline)
    }

    /// The color the mark is drawn in.
    pub fn color(self) -> Color32 {
        match self {
            Self::IcfBox => Color32::from_rgb(0, 150, 170),
            Self::EmBox => Color32::from_rgb(220, 60, 60),
            Self::Baseline => Color32::from_rgb(40, 110, 230),
            Self::CapHeight => Color32::from_rgb(40, 160, 70),
            Self::AscentDescent => Color32::from_rgb(230, 140, 30),
            Self::Ascender => Color32::from_rgb(150, 80, 200),
            Self::XHeight => Color32::from_rgb(200, 60, 160),
        }
    }
}

/// The fields Show Sample adds to the dialog when it opens: hidden, at 100%, with the marks of
/// [`Mark::shown_at_first`].
pub fn defaults(fields: &mut Map<String, Value>) {
    fields.insert("sample".into(), json!(false));
    fields.insert("zoom".into(), json!(100));
    for m in Mark::ALL {
        fields.insert(m.field().into(), json!(m.shown_at_first()));
    }
}

/// Whether `field` is one of Show Sample's.
pub fn is_field(field: &str) -> bool {
    field == "sample" || field == "zoom" || Mark::ALL.iter().any(|m| m.field() == field)
}

/// What Show Sample's `field` holds once it is set to `value`, or why it can't take it: `sample` and the marks take true
/// or false, and `zoom` one of [`ZOOMS`], which it holds as an integer.
pub fn read_field(field: &str, value: &Value) -> Result<Value, String> {
    if field == "zoom" {
        let zoom = whole_number::<u64>(value).filter(|z| ZOOMS.contains(z));
        return zoom.map(Value::from).ok_or_else(|| format!("`{field}` must be one of {}", ZOOMS.map(|z| z.to_string()).join(", ")));
    }
    if value.is_boolean() { Ok(value.clone()) } else { Err(format!("`{field}` must be true or false")) }
}

/// The Zoom `fields` hold, 100 when it holds none of [`ZOOMS`].
fn zoom(fields: &Map<String, Value>) -> u64 {
    fields.get("zoom").and_then(Value::as_u64).filter(|z| ZOOMS.contains(z)).unwrap_or(100)
}

/// Whether Show Sample is on.
pub fn shown(fields: &Map<String, Value>) -> bool {
    on(fields, "sample")
}

/// Whether the sample field `field` is on.
fn on(fields: &Map<String, Value>, field: &str) -> bool {
    fields.get(field).and_then(Value::as_bool).unwrap_or(false)
}

/// The heights the marks are drawn at, in points above the baseline (a mark's line is not drawn
/// when its height is `None`). The baseline is at 0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Heights {
    /// The em box's bottom and top.
    pub em_box: Option<(f64, f64)>,
    /// The ICF box's bottom and top.
    pub icf_box: Option<(f64, f64)>,
    /// The height of the capital letters.
    pub cap_height: Option<f64>,
    /// The height of the letter x.
    pub x_height: Option<f64>,
    /// The lowest descent and the highest ascent.
    pub ascent_descent: Option<(f64, f64)>,
    /// The top of the tallest glyph.
    pub ascender: Option<f64>,
}

impl Heights {
    /// The heights of mark `m`.
    fn of(&self, m: Mark) -> Vec<f64> {
        let pair = |p: Option<(f64, f64)>| p.map_or_else(Vec::new, |(a, b)| vec![a, b]);
        match m {
            Mark::IcfBox => pair(self.icf_box),
            Mark::EmBox => pair(self.em_box),
            Mark::Baseline => vec![0.0],
            Mark::CapHeight => self.cap_height.into_iter().collect(),
            Mark::AscentDescent => pair(self.ascent_descent),
            Mark::Ascender => self.ascender.into_iter().collect(),
            Mark::XHeight => self.x_height.into_iter().collect(),
        }
    }
}

/// `f` as the sample sets it: named [`NAME`], without its custom sets when one of them can't be
/// used (a set whose name is empty or shared while it is typed).
fn sample_font(f: &CompositeFont) -> CompositeFont {
    let mut s = f.clone();
    s.name = NAME.to_string();
    if s.check().is_err() {
        s.custom.clear();
    }
    s
}

/// [`TEXT`], then the first character of each of `f`'s custom sets that it does not hold yet.
pub(super) fn text(f: &CompositeFont) -> String {
    let mut t = TEXT.to_string();
    for c in f.custom.iter().filter_map(|s| s.characters.chars().next()) {
        if !t.contains(c) {
            t.push(c);
        }
    }
    t
}

/// The outlines of the sample of `f` set at `size` points with its baseline at y 0 (y down), and
/// the heights of its marks.
pub(super) fn measure(f: &CompositeFont, size: f64) -> (BezPath, Heights) {
    let db = FontDb::global();
    let font = sample_font(f);
    let _lent = db.lend_composite_fonts(std::slice::from_ref(&font));
    let text = text(&font);
    let style = CharStyle { font_family: NAME.to_string(), size, ..Default::default() };
    let layout = vectorcraft_text::layout(db, &TextObject::point(Point::ZERO, &text, style));
    let path = layout.to_bezpath();
    let classes = font.classes();
    // The face of character `c`'s part, the face layout draws it in (a fallback face when the part's
    // font lacks it), the size of its em and the shift of its baseline (points), and its part's
    // vertical scale, as layout sets them: Kana scaled at center keep the middle of their part's em
    // box where it is.
    let placed = |c: char| {
        let (part_face, _) = db.composite_resolve(NAME, c)?;
        let drawn = text.find(c).and_then(|at| layout.glyphs.iter().find(|g| g.byte == at)).and_then(|g| db.face_by_id(g.font_id));
        let class = classes.of(c);
        let p = font.part(class).unwrap_or(&font.parts.kanji);
        let em = size * p.size / 100.0;
        let mut shift = size * p.baseline / 100.0;
        if class == CompositeClass::Fixed(CharClass::Kana) && p.scale_at_center && p.v_scale != 100.0 {
            shift += em * part_face.ideographic_centre() * (1.0 - p.v_scale / 100.0);
        }
        let drawn = drawn.unwrap_or_else(|| part_face.clone());
        Some((part_face, drawn, em, shift, p.v_scale / 100.0))
    };
    let mut h = Heights::default();
    // The em box and ICF box are those of the part that sets the sample's first Kanji (the Kanji
    // part, or a custom set that holds that character), as layout measures that part's face for
    // Scale at Center.
    if let Some((face, _, em, shift, v)) = TEXT.chars().next().and_then(placed) {
        let tall = em * v;
        let mid = shift + face.ideographic_centre() * tall;
        let (bottom, top) = (mid - tall * 0.5, mid + tall * 0.5);
        let m = face.icf_margins();
        h.em_box = Some((bottom, top));
        h.icf_box = Some((bottom + m.bottom * tall, top - m.top * tall));
    }
    if let Some((_, face, em, shift, v)) = placed('A') {
        let height = |r| face.font_height(r, false);
        let cap = height(FontHeightReference::CapHeight).unwrap_or_else(|| face.cap_height() / face.units_per_em());
        h.cap_height = Some(shift + cap * em * v);
        let x = height(FontHeightReference::XHeight).unwrap_or_else(|| face.x_height() / face.units_per_em());
        h.x_height = Some(shift + x * em * v);
    }
    let mut seen = Vec::new();
    for c in text.chars().filter(|c| !c.is_whitespace()) {
        let Some((_, face, em, shift, v)) = placed(c) else { continue };
        if seen.contains(&(face.id(), em.to_bits(), shift.to_bits(), v.to_bits())) {
            continue;
        }
        seen.push((face.id(), em.to_bits(), shift.to_bits(), v.to_bits()));
        let (ascent, descent) = face.vertical_metrics();
        let scale = em * v / face.units_per_em();
        let (low, high) = (shift - descent * scale, shift + ascent * scale);
        h.ascent_descent = Some(h.ascent_descent.map_or((low, high), |(l, t)| (l.min(low), t.max(high))));
    }
    // Outlines, color glyphs and bitmap glyphs alike.
    h.ascender = layout.ink_bounds().filter(|ink| ink.height() > 0.0).map(|ink| -ink.y0);
    (path, h)
}

thread_local! {
    static RENDERER: vectorcraft_render::KeptRenderer = vectorcraft_render::KeptRenderer::new();
}

/// Show Sample's area under the table: the sample of `f` with the marks `fields` show, then a swatch
/// and a toggle for each mark and Zoom beside it, or under it in a narrow window. The sample shrinks to
/// a room narrower than itself. Zoom writes live proposals into `fields`, restores its opening
/// percentage on cancellation and preserves a later automation edit.
pub fn show(ui: &mut Ui, fields: &mut Map<String, Value>, f: &CompositeFont) {
    let zoom_now = zoom(fields);
    let marks: Vec<Mark> = Mark::ALL.into_iter().filter(|m| on(fields, m.field())).collect();
    let env = Env::of(ui);
    let ink = StyleCx::of_env(ui.ctx(), &env).color(env.tokens.color.text.normal).egui();
    // The image changes with everything it is drawn from; the picture keeps its texture while the revision holds.
    let revision = Revision::of(&(
        serde_json::to_string(f).unwrap_or_default(),
        zoom_now,
        ink.to_array(),
        FontDb::global().generation(),
        marks.iter().map(|m| m.field()).collect::<Vec<_>>(),
    ));
    // Drawn at the pixels the picture is shown at, so a line one pixel high keeps its row.
    let render = |across: usize| image(f, zoom_now, &marks, across as f32 / WIDTH, ink);
    let entries: Vec<Entry<u64>> = ZOOMS.iter().map(|z| Entry::new(*z, format!("{z}%"))).collect();
    // A dialog as wide as the sample offers it its own width, less a rounding.
    let own_width = env.tokens.size.thumb.sample.lg * WIDTH / HEIGHT;
    let fits = own_width <= ui.available_width() + 0.5;
    let (columns, extent) = if fits { (BESIDE, PictureSize::Sample(ThumbSize::Large)) } else { (UNDER, PictureSize::Fill) };
    Grid::new(columns).cells(CellAlign::Top).show(ui, |ui, _| {
        Picture::sized(tl!("Sample"), PICTURE_KEY, render)
            .revision(revision)
            .aspect(ThumbAspect::new(WIDTH as u16, HEIGHT as u16))
            .extent(extent)
            .show(ui);
        Stack::new().show(ui, |ui, _| {
            for m in Mark::ALL {
                Row::new().id_salt(m.field()).show(ui, |ui, _| {
                    Swatch::new(m.label(), Srgba::from(m.color())).show(ui);
                    let toggled = ToggleButton::new(m.label(), Bind::given(on(fields, m.field()))).show(ui);
                    if let Some(now) = toggled.value().copied() {
                        fields.insert(m.field().into(), json!(now));
                    }
                });
            }
            Field::new(tl!("Zoom")).id_salt("zoom").show(ui, |ui, _| {
                let mut chosen_zoom = zoom_now;
                Select::new(tl!("Zoom"), Bind::bound(&mut chosen_zoom), &entries).show(ui);
                if chosen_zoom != zoom_now {
                    fields.insert("zoom".into(), json!(chosen_zoom));
                }
            });
        });
    });
}

/// Where the baseline goes, in points down from the top of an image `height` points high: the em
/// box's middle (else 0.38 em above the baseline) at the middle of the image.
fn baseline(h: &Heights, size: f64, height: f32) -> f64 {
    let mid = h.em_box.map_or(size * 0.38, |(bottom, top)| (bottom + top) * 0.5);
    f64::from(height) * 0.5 + mid
}

/// The sample of `f` at `zoom` percent, [`WIDTH`] by [`HEIGHT`] points at `ppp` pixels per point, its
/// em box centered, with the lines of `marks` drawn into the pixels at the heights [`measure`] gives.
fn image(f: &CompositeFont, zoom: u64, marks: &[Mark], ppp: f32, ink: Color32) -> egui::ColorImage {
    let size = SIZE * zoom as f64 / 100.0;
    let (_, heights) = measure(f, size);
    let base = baseline(&heights, size, HEIGHT);
    let pixels = |points: f32| (points * ppp).round().clamp(1.0, f32::from(u16::MAX)) as u16;
    let mut rendered = draw(f, size, base, (pixels(WIDTH), pixels(HEIGHT)), ppp, ink);
    for m in marks {
        for y in heights.of(*m) {
            mark_line(&mut rendered, ((base - y) as f32 * ppp).round(), ppp.ceil().max(1.0) as usize, m.color());
        }
    }
    crate::canvas::color_image_owned(rendered)
}

/// Draws a horizontal line `thickness` pixels thick from row `y` across `image`; a row outside it draws nothing.
fn mark_line(image: &mut vectorcraft_render::Rendered<Vec<u32>>, y: f32, thickness: usize, color: Color32) {
    if !y.is_finite() || y < 0.0 {
        return;
    }
    let (width, height) = (image.width as usize, image.height as usize);
    let first = y as usize;
    let word = u32::from_ne_bytes(color.to_array());
    for row in first..first.saturating_add(thickness).min(height) {
        let start = row.saturating_mul(width);
        if let Some(line) = image.pixels.get_mut(start..start.saturating_add(width)) {
            line.fill(word);
        }
    }
}

/// The sample of `f` set at `size` points in `ink`, its baseline `baseline` points down from the
/// top, drawn by the renderer as the canvas draws type (color and bitmap glyphs in their own
/// colors) into `px` pixels at `ppp` pixels per point.
pub(super) fn draw(f: &CompositeFont, size: f64, baseline: f64, px: (u16, u16), ppp: f32, ink: Color32) -> vectorcraft_render::Rendered<Vec<u32>> {
    let (w, h) = px;
    let mut doc = vectorcraft_doc::Document::new(f64::from(w) / f64::from(ppp), f64::from(h) / f64::from(ppp));
    let font = sample_font(f);
    let sample = text(&font);
    *doc.composite_fonts = vec![font];
    let [r, g, b, _] = ink.to_normalized_gamma_f32();
    let fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(r, g, b));
    let style = CharStyle { font_family: NAME.to_string(), size, fill, ..Default::default() };
    let t = TextObject::point(Point::new(INSET, baseline), &sample, style);
    let node = std::sync::Arc::new(vectorcraft_doc::Node::new(doc.alloc_id(), vectorcraft_doc::NodeKind::Text(Box::new(t))));
    let view = Affine::scale(f64::from(ppp));
    let empty = || vectorcraft_render::Rendered { width: u32::from(w), height: u32::from(h), pixels: vec![0; usize::from(w) * usize::from(h)] };
    let opts = vectorcraft_render::RenderOptions::for_preview();
    RENDERER.with(|r| r.borrow_mut().render_node_words_with(&doc, &node, w, h, view, &opts)).unwrap_or_else(empty)
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{BezPath, Color32, CompositeFont, Heights, Mark};

    /// `TEXT` of this module.
    pub const TEXT: &str = super::TEXT;

    /// `draw` of this module.
    pub fn draw(f: &CompositeFont, size: f64, baseline: f64, px: (u16, u16), ppp: f32, ink: Color32) -> vectorcraft_render::Rendered<Vec<u32>> {
        super::draw(f, size, baseline, px, ppp, ink)
    }

    /// `image` of this module.
    pub fn image(f: &CompositeFont, zoom: u64, marks: &[Mark], ppp: f32, ink: Color32) -> egui::ColorImage {
        super::image(f, zoom, marks, ppp, ink)
    }

    /// `measure` of this module.
    pub fn measure(f: &CompositeFont, size: f64) -> (BezPath, Heights) {
        super::measure(f, size)
    }

    /// `text` of this module.
    pub fn text(f: &CompositeFont) -> String {
        super::text(f)
    }
}
