use craft_geom::Point;

use super::entry::RgbInCmyk;
use super::{
    Affine, Arc, BTreeSet, BezPath, BlendMode, Color, Compatibility, Document, Exporter, Fill, FillRule, HashMap, HashSet, NameLimit, Node,
    NormalizedF32, Path, PathBuilder, PathEl, Rect, Shape, ShortenedNames, Standard, Surface, SymbolBoxes, cmyk, krilla, luma, rgb,
};

pub(super) use crate::surface::xf;

/// The warning for an image left out because it can't be decoded: the note raster exports give
/// (`vectorcraft-engine`'s `rasterfx::undecoded_warning`).
pub(super) const UNDECODED: &str = "an image couldn't be decoded and is missing from the picture";

/// The warning for an image left out because its colors can't be converted as the Output
/// settings ask, although it could be written in its own colors.
pub(super) const UNCONVERTED: &str = "an image couldn't be converted to the Output destination and is missing from the picture";

/// [`UNCONVERTED`] for a CMYK image whose inks there isn't enough memory for
/// ([`crate::images::Recoded::no_memory`]).
pub(super) const UNCONVERTED_NO_MEMORY: &str =
    "there isn't enough memory to convert the inks of a CMYK image to the Output destination: it is missing from the picture";

/// The warning for an image that a print job in sRGB ([`Exporter::plain_rgb`]) can't convert, and
/// prints as it is.
pub(super) const OWN_COLORS: &str = "an image couldn't be converted to sRGB: it prints in its own colors";

/// The warning for an image of `w` × `h` pixels left out because decoding and resampling it
/// would hold more than the memory budget of one image allows
/// ([`crate::images::Recoded::budget_refused`]).
pub(super) fn over_budget((w, h): (u32, u32)) -> String {
    format!("an image of {w} × {h} pixels exceeds the export memory budget and is missing from the picture")
}

/// The warning for an image of `w` × `h` pixels, more than are written
/// ([`crate::images::MAX_EMBED_PIXELS`]), written scaled down to `nw` × `nh`.
pub(super) fn scaled_down((w, h): (u32, u32), (nw, nh): (u32, u32)) -> String {
    format!("an image of {w} × {h} pixels was scaled down and written at {nw} × {nh} pixels")
}

/// The warning for an image of `w` × `h` pixels, more than are written
/// ([`crate::images::MAX_EMBED_PIXELS`]), left out because it couldn't be scaled down.
pub(super) fn too_large((w, h): (u32, u32)) -> String {
    format!("an image of {w} × {h} pixels is too large to write and is missing from the picture")
}

/// The warning for an image whose placement cannot be written.
pub(super) const UNWRITABLE_IMAGE: &str = "an image couldn't be written and is missing from the picture";

/// The warning for opacity mask art past [`MAX_COORD`]: the masked object is left out, as the mask
/// without that art would hide other parts of it.
pub(super) const UNWRITABLE_MASK_ART: &str =
    "art in an opacity mask is too large or too far away to write, and the object with that mask is missing from the picture";

/// The art boxes of the symbols of `doc`, with the room that the brush art in them takes.
pub(super) fn art_boxes(doc: &Document) -> SymbolBoxes<'_> {
    doc.symbol_boxes().quick().with_brush_art(vectorcraft_brush::instance_reach).with_brush_check(vectorcraft_brush::is_brush)
}

impl<'a> Exporter<'a> {
    /// Sets whether overprinting characters are drawn with Darken ([`Self::darken_overprints`]). A
    /// see-through group then lets them reach the art below it, as it does their fills and strokes.
    pub(crate) fn set_darken_overprints(&mut self, on: bool) {
        self.darken_overprints = on;
        self.count_overprints(on);
    }

    /// Makes [`Self::symbols`] count overprinting characters as blending when `characters`, and
    /// overprinting brushed strokes when a plate is drawn ([`Self::brush_plate`]).
    pub(super) fn count_overprints(&mut self, characters: bool) {
        let boxes = std::mem::replace(&mut self.symbols, self.doc.symbol_boxes());
        self.symbols = boxes.with_darkened_characters(characters).with_brush_plate(self.brush_plate.is_some());
    }

    /// An exporter of `doc` writing images as `set` says; layers whose Print option is off are
    /// left out.
    pub(crate) fn new(doc: &'a Document, set: &'a crate::PdfSettings) -> Self {
        Self {
            doc,
            symbols: art_boxes(doc),
            links_from: None,
            warnings: vec![],
            has_spot_plate: Default::default(),
            images: HashMap::new(),
            image_left_out: None,
            unseen_art: false,
            lacks_inks: false,
            shared_masks: HashMap::new(),
            piece_image: None,
            mask_alphas: HashMap::new(),
            warp_size: None,
            tile_placement: craft_geom::Affine::IDENTITY,
            cell_space: craft_geom::Affine::IDENTITY,
            drawn_space: craft_geom::Affine::IDENTITY,
            art_parts: vec![],
            art_clips: vec![],
            brushes: Default::default(),
            brush_effects: Default::default(),
            brush_plate: doc.brush_plate.as_ref().filter(|plate| !plate.is_postscript()),
            brush_colors: None,
            mounted_origin: craft_geom::Vec2::ZERO,
            page_xf: Affine::IDENTITY,
            knockout: doc.page_knockout,
            lab_spots: vec![],
            rgb_spots: vec![],
            shortened_inks: ShortenedNames::new(doc, NameLimit::PDF),
            long_inks: BTreeSet::new(),
            interpolate: set.standard != Standard::PdfA2b,
            pdf13: set.pdf13(),
            flattened: false,
            masked: false,
            translucent_contour: false,
            calculators: set.standard != Standard::PdfA2b,
            shown_colors: false,
            // PDF 1.3 and 1.4 files are written with the PDF 1.4 settings ([`Writer::new`]).
            sixteen_bit: !matches!(set.compatibility, Compatibility::Pdf13 | Compatibility::Pdf14),
            // A DeviceN space holds at most 8 inks in PDF 1.4 (PDF Reference, third edition, table C.1)
            // and 32 from PDF 1.5 on.
            most_colorants: match set.compatibility {
                Compatibility::Pdf13 | Compatibility::Pdf14 => 8,
                _ => krilla::color::device_n::DeviceNSpace::MAX_COLORANTS,
            },
            compression: &set.compression,
            non_printing: false,
            intent: vectorcraft_color::cms::active().settings().intent,
            see_through: HashMap::new(),
            opaque_images: HashMap::new(),
            repeats_left: None,
            out: Arc::default(),
            convert: true,
            plain_rgb: false,
            rich_black: false,
            ink_colors: false,
            rgb_in_cmyk: RgbInCmyk::default(),
            outline_text: set.advanced.outline_text,
            fonts: HashMap::new(),
            layers: false,
            layer_index: crate::forms::pdf_layers(doc).iter().enumerate().map(|(i, l)| (address(l.node), i)).collect(),
            in_layer: 0,
            paper: Rect::ZERO,
            symbols_placing: Default::default(),
            type_boxes: Default::default(),
            shown: None,
            page_unit: 1.0,
            page_height: 0.0,
            open_symbols: Vec::new(),
            symbol_nodes: 0,
            symbol_limit: vectorcraft_doc::MAX_SYMBOL_NODES,
            mask_symbol_nodes: 0,
            in_knockout_mask: false,
            mask_objects: 0,
            mask_art_left_out: false,
            unshown_mask_room: Some(Default::default()),
            overprint: false,
            tiles_overprint: false,
            brush_overprints: false,
            overprint_blends: false,
            inkless_covers: false,
            inkless_blends: false,
            split_resources: false,
            gradients_in_group: false,
            gradients_cover: None,
            slice_inks: [false; 4],
            drawn_mesh: None,
            tiles_knock_out: false,
            tile_inks: HashMap::new(),
            blending_stand_ins: HashMap::new(),
            blending_tiles: HashMap::new(),
            darken_overprints: false,
            discard_white: None,
            overprinted: false,
            invisible: false,
            tagging: crate::tags::Tagging::Off,
            tags: vec![],
            linked: crate::tags::PageLinks::default(),
            inline_depth: 0,
            pattern_depth: 0,
            tile_work: Default::default(),
            period_copies: Default::default(),
            period_cells: Default::default(),
            mask_tile_work: Default::default(),
            nested_mask_tiles: 0,
            left_out: HashSet::new(),
        }
    }

    /// The current drawing space of `s` → points on the page, without the page's y flip: through the
    /// cell of the tiling pattern being drawn and the page's unit. Images of gradients are sized by it.
    pub(super) fn on_page(&self, s: &Surface) -> Affine {
        Affine::scale(self.page_unit) * self.cell_space * ctm(s)
    }
}

/// Glyphs written together as real text: the same font, size and orientation on one layout line.
pub(super) struct GlyphLine {
    pub(super) face: u32,
    pub(super) font: krilla::text::Font,
    pub(super) size: f64,
    /// The glyph space (krilla's, y down, at `size`) → text space, at the line's start.
    pub(super) frame: Affine,
    /// The layout line (or vertical column); offsets alone do not identify a line.
    pub(super) layout_line: usize,
    /// Glyph id, position and horizontal advance (in glyph space), and the characters it
    /// stands for (bytes of the plain text, or of the list marker's text).
    pub(super) glyphs: Vec<(u32, Point, f64, std::ops::Range<usize>)>,
    /// The list marker the glyphs belong to, by its first glyph's index in the layout
    /// ([`TextLayout::marker_of`]); `None` for glyphs of the plain text.
    pub(super) marker: Option<usize>,
}

/// Most pixels along a side of a freeform gradient's image (its colour field is smooth).
pub(super) const MAX_FIELD_PX: f64 = 512.0;

/// Most pixels along a side of a linear or radial gradient's image.
pub(super) const MAX_GRADIENT_PX: f64 = 4096.0;

/// The largest magnitude a coordinate, length or transform entry may have in the content stream it
/// is drawn into (for glyph spacing, in thousandths of an em). Art that would go beyond it is left
/// out. A PDF/A-2 file may hold only integers from -2,147,483,648 to 2,147,483,647 (ISO 19005-2,
/// 6.1.13). The PDF writer writes a whole number in the `i32` range as an integer, and in builds
/// with overflow checks it panics on -2,147,483,648.
pub(super) const MAX_COORD: f64 = 1e9;

/// The current transform of surface `s` in the content stream it draws into, without that stream's
/// root transform (a page's y flip).
pub(super) fn ctm(s: &Surface) -> Affine {
    let t = s.ctm();
    Affine::new([t.sx(), t.ky(), t.kx(), t.sy(), t.tx(), t.ty()].map(f64::from))
}

/// Are `values` finite and within [`MAX_COORD`]?
pub(super) fn in_range(values: &[f64]) -> bool {
    values.iter().all(|v| v.is_finite() && v.abs() <= MAX_COORD)
}

/// Can art spanning `b`, in the space `space` maps into the one `s` draws in, be written: `b`, the
/// transform of `s` followed by `space`, and `b` through that transform all within [`MAX_COORD`]?
pub(super) fn writable(s: &Surface, space: Affine, b: Rect) -> bool {
    writable_through(ctm(s) * space, b)
}

/// [`writable`] for art drawn under the transform `t`.
pub(super) fn writable_through(t: Affine, b: Rect) -> bool {
    let to = t.transform_rect_bbox(b);
    in_range(&t.as_coeffs()) && in_range(&[b.x0, b.y0, b.x1, b.y1, to.x0, to.y0, to.x1, to.y1])
}

/// `bp` as a path to draw on `s`; `None` when it is empty or reaches beyond [`MAX_COORD`] there.
pub(super) fn to_path(s: &Surface, bp: &BezPath) -> Option<Path> {
    if !writable(s, Affine::IDENTITY, bp.control_box()) {
        return None;
    }
    let mut pb = PathBuilder::new();
    for el in bp.elements() {
        match *el {
            PathEl::MoveTo(p) => pb.move_to(p.x as f32, p.y as f32),
            PathEl::LineTo(p) => pb.line_to(p.x as f32, p.y as f32),
            PathEl::QuadTo(a, p) => pb.quad_to(a.x as f32, a.y as f32, p.x as f32, p.y as f32),
            PathEl::CurveTo(a, b, p) => pb.cubic_to(a.x as f32, a.y as f32, b.x as f32, b.y as f32, p.x as f32, p.y as f32),
            PathEl::ClosePath => pb.close(),
        }
    }
    pb.finish()
}

pub(super) fn norm(v: f32) -> NormalizedF32 {
    NormalizedF32::new(if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 }).unwrap_or(NormalizedF32::ONE)
}

pub(super) fn rule(r: FillRule) -> krilla::paint::FillRule {
    match r {
        FillRule::NonZero => krilla::paint::FillRule::NonZero,
        FillRule::EvenOdd => krilla::paint::FillRule::EvenOdd,
    }
}

pub(super) fn blend(b: BlendMode) -> krilla::blend::BlendMode {
    use krilla::blend::BlendMode as K;
    match b {
        BlendMode::Normal => K::Normal,
        BlendMode::Darken => K::Darken,
        BlendMode::Multiply => K::Multiply,
        BlendMode::ColorBurn => K::ColorBurn,
        BlendMode::Lighten => K::Lighten,
        BlendMode::Screen => K::Screen,
        BlendMode::ColorDodge => K::ColorDodge,
        BlendMode::Overlay => K::Overlay,
        BlendMode::SoftLight => K::SoftLight,
        BlendMode::HardLight => K::HardLight,
        BlendMode::Difference => K::Difference,
        BlendMode::Exclusion => K::Exclusion,
        BlendMode::Hue => K::Hue,
        BlendMode::Saturation => K::Saturation,
        BlendMode::Color => K::Color,
        BlendMode::Luminosity => K::Luminosity,
    }
}

pub(super) fn q(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub(super) fn color(c: &Color) -> krilla::color::Color {
    match *c {
        Color::Rgb { r, g, b } => rgb::Color::new(q(r), q(g), q(b)).into(),
        // Inks and grey keep their values: C75 is written as 0.75, not 191/255.
        Color::Cmyk { c, m, y, k } => cmyk::Color::new_f32(c, m, y, k).into(),
        // VectorCraft grey is ink coverage (0 = white); PDF DeviceGray is lightness.
        Color::Gray { k } => luma::Color::new_f32(1.0 - k).into(),
        Color::Lab { .. } => {
            let [r, g, b] = c.to_rgb();
            rgb::Color::new(q(r), q(g), q(b)).into()
        }
    }
}

/// Fill the page (with a margin) with a grey level (0 = black, 255 = white) at `opacity`: mask
/// backdrops. The fill stops at [`MAX_COORD`], past which no art is written, and has no margin
/// when the transform of `s` takes the margin past it.
#[inline(never)]
pub(super) fn cover(s: &mut Surface, page: Rect, level: u8, opacity: f32) {
    let limits = Rect::new(-MAX_COORD, -MAX_COORD, MAX_COORD, MAX_COORD);
    let filled = |margin: f64| to_path(s, &page.inflate(margin, margin).intersect(limits).to_path(0.1));
    let Some(p) = filled(1.0).or_else(|| filled(0.0)) else { return };
    s.set_stroke(None);
    s.set_fill(Some(Fill { paint: rgb::Color::new(level, level, level).into(), opacity: norm(opacity), rule: krilla::paint::FillRule::NonZero }));
    s.draw_path(&p);
}

/// Whether [`cover`] fills `page` on `s`: a sheared space can take its corners past [`MAX_COORD`].
pub(super) fn covers(s: &Surface, page: Rect) -> bool {
    writable(s, Affine::IDENTITY, page.intersect(Rect::new(-MAX_COORD, -MAX_COORD, MAX_COORD, MAX_COORD)))
}

/// An alpha mask of constant `alpha` over the page. A group drawn through it is a transparency
/// group of that opacity that, unlike the writer's opacity groups, is not isolated.
/// The cover is white, so a reader that takes every soft mask as a luminosity mask shows the same.
pub(super) fn constant_mask(s: &mut Surface, page: Rect, alpha: f32) -> krilla::mask::Mask {
    alpha_mask(s, |ms| cover(ms, page, 255, alpha))
}

/// A mask that shows art drawn through it on `s` where `draw` paints, as opaque as `draw` paints there.
/// `draw` paints in the current drawing space of `s`, in white: a reader that takes every soft mask as
/// a luminosity mask then shows the same.
pub(super) fn alpha_mask(s: &mut Surface, draw: impl FnOnce(&mut Surface)) -> krilla::mask::Mask {
    let transform = s.group_transform();
    let split = s.splits_resources();
    let mut sb = s.stream_builder();
    let mut ms = Surface::separate_stream(sb.surface(), split);
    ms.push_transform(&transform);
    draw(&mut ms);
    ms.pop();
    ms.finish();
    krilla::mask::Mask::new(sb.finish(), krilla::mask::MaskType::Alpha)
}

/// The white that the masks of [`alpha_mask`] are painted in.
pub(super) fn white() -> krilla::paint::Paint {
    rgb::Color::new(255, 255, 255).into()
}

/// A node's address, to tell the very node apart from equal ones.
pub(super) fn address(n: &Node) -> usize {
    std::ptr::from_ref(n).addr()
}

pub(super) fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// Whether `a` and `b` have some area in common. Boxes that only touch have none, and neither has a
/// box without an area.
pub(super) fn rects_share_area(a: Rect, b: Rect) -> bool {
    let shared = a.intersect(b);
    shared.x0 < shared.x1 && shared.y0 < shared.y1
}
