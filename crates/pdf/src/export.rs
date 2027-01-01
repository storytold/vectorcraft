//! Document → PDF (krilla). Mirrors the tree walk of `vectorcraft-render`.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft::pdf::write::backend as krilla;
use craft::pdf::write::{self, Metadata};
use craft_geom::{Affine, BezPath, FillRule, Rect};
use krilla::color::separation::{Color as SepColor, SeparationColorant, SeparationSpace};
use krilla::color::{cmyk, luma, rgb};
use krilla::configure::{Archival, PdfVersion};
use krilla::geom::{Path, PathBuilder, Size};
use krilla::image::Image;
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{Fill, LinearGradient, RadialGradient, SpreadMethod, Stop, Stroke, StrokeDash, SweepGradient};
use krilla::text::{GlyphId, KrillaGlyph};
use kurbo::{PathEl, Shape, Vec2};
use vectorcraft_color::{BlendMode, Color, GradientKind, Paint};
use vectorcraft_doc::ink_names::{NameLimit, ShortenedNames};
use vectorcraft_doc::{AppearanceItem, Document, LineCap, LineJoin, Node, NodeKind, StrokeAlign, StrokeLayer, SymbolBoxes, TextObject};
use vectorcraft_effects::stroke::{self, WrittenShape};
use vectorcraft_text::embed::Embedding;
use vectorcraft_text::{ListMarker, TextLayout};

use crate::forms::Mark;
use crate::lab_spot::{find, rfind};
use crate::marks::PageBoxes;
use crate::output::ColorOut;
use crate::surface::Surface;
use crate::{Compatibility, ExportReport, PdfError, PdfOptions, Standard};

mod clip;
mod covered_spots;
mod entry;
mod exporter;
mod images;
mod links;
mod long_stroke;
mod nodes;
pub(super) mod paint;
mod parts;
mod text;
mod tile_inks;
mod transparency;
mod writer;

#[cfg(test)]
pub(crate) use entry::too_many_resources;
pub use entry::{CMYK_DOCUMENT, check_page_sizes, export, export_with_report, page_areas, page_art_areas, writes_hidden_layers};
pub(crate) use entry::{RgbInCmyk, grouping_masked_pages, leaving_out_undecodable};
#[cfg(test)]
use exporter::{MAX_COORD, writable, xf};
#[cfg(test)]
use images::png_16_bit;
pub(crate) use links::{MAX_PDF_STRING_BYTES, opens, uri_bytes};
#[cfg(test)]
pub(crate) use links::{TOO_MANY_LINKS, TOO_MANY_TAGGED_LINKS};
#[cfg(test)]
pub(crate) use nodes::{
    GENERATION_LIMIT, KNOCKOUT_BRUSHES, KNOCKOUT_FILL, KNOCKOUT_HIDDEN, KNOCKOUT_HIDES, KNOCKOUT_ONE_LAYER, KNOCKOUT_SHAPES, KNOCKOUT_UNSHOWN,
    KNOCKOUT_WARP_PIECES, MASKS_DRAWN, MAX_KNOCKOUT_MASK_OBJECTS, MEASURES, OPACITY_KNOCKS_OUT,
};
#[cfg(test)]
pub(crate) use paint::{CMYK_KEPT_BESIDE_SPOT, COVERED_SPOTS_SHOW, GRADIENTS_KNOCK_OUT, INK_COVERAGE, INK_SPACES, PDFA_KNOCKS_OUT, SOLIDS_KNOCK_OUT};
#[cfg(test)]
pub(crate) use tile_inks::TILES_KNOCK_OUT;
pub(crate) use writer::{Sheet, Writer, luminosity_mask_groups, mask_art};

/// Layout against the document's current inline symbol dimensions.
pub(crate) fn text_layout<'a>(doc: &Document, text: &'a TextObject) -> (Cow<'a, TextObject>, Arc<TextLayout>) {
    let text = doc.inline_resolved(text);
    let layout = vectorcraft_text::laid_out(&text);
    (text, layout)
}

pub(crate) use vectorcraft_doc::MAX_INLINE_DEPTH;

pub(crate) struct Exporter<'a> {
    doc: &'a Document,
    /// The art boxes of `doc`'s symbols, which the walk measures symbol instances by when it
    /// leaves out objects outside the page ([`SymbolBoxes::quick`]). The box of an instance whose
    /// art holds brushed strokes grows by as far as their brush art can paint
    /// ([`SymbolBoxes::with_brush_art`]).
    symbols: SymbolBoxes<'a>,
    /// The document whose linked objects the pages' links cover, when it isn't `doc`
    /// ([`crate::PdfOptions::links_from`]), with the art boxes of its symbols.
    links_from: Option<(&'a Document, SymbolBoxes<'a>)>,
    warnings: Vec<String>,
    /// Whether the document has a spot ink with a plate of its own, checked for the first piece of a
    /// mesh that mixes Registration with another color.
    has_spot_plate: OnceCell<bool>,
    /// The images made so far (`None`: left out), by what they were made from.
    images: HashMap<images::ImageKey, Option<Image>>,
    /// `Some` while opacity mask art is written: whether an image in it was left out, or other art
    /// past the coordinates a file holds ([`Exporter::past_limits`]). `None` for [`Self::unseen_art`].
    image_left_out: Option<bool>,
    /// While art that shows nothing is drawn ([`Exporter::with_unseen`]), the art of the opacity masks
    /// in it included: what of it is left out changes nothing in the picture.
    unseen_art: bool,
    /// Whether a CMYK image of the page's own art ([`Exporter::on_page`]) was left out, or written
    /// in RGB or without its spot plates, because there isn't enough memory for its inks.
    pub(crate) lacks_inks: bool,
    /// While a part a clipping path paints is drawn: the opacity masks its parts share
    /// ([`vectorcraft_doc::OpacityMask::shared_by`]). Empty while mask art is drawn.
    shared_masks: nodes::SharedMasks,
    /// While the pieces of a distorted image whose opacity mask is its own pixel grid are written:
    /// its image key, the image written with the mask as its alpha, which each piece draws, and that
    /// alpha.
    piece_image: Option<images::PieceImage>,
    /// Soft masks for seam checks on distorted images, keyed by the cached image. An opaque mask
    /// has a `None` entry.
    mask_alphas: HashMap<images::ImageKey, crate::images::WrittenAlpha>,
    /// While the pieces of a mesh-warped image are written: the size its pixels are resampled for
    /// ([`Exporter::warp_image_size`]).
    warp_size: Option<images::SharedSize>,
    /// The placement of the pattern tile (written as an instance or as the cell of a tiling pattern),
    /// the linked file and the type being written, which places the art in it: images are resampled,
    /// distorted images are cut, and strokes and the clips outside them are outlined for their size
    /// under it.
    tile_placement: craft_geom::Affine,
    /// The space of the cell of the tiling pattern being drawn → the page: the cell's stream starts
    /// without the transform the pattern is painted under ([`Exporter::on_page`]). The identity
    /// outside of such cells.
    cell_space: craft_geom::Affine,
    /// The page → the space the canvas draws the image of the pattern tiles being drawn in
    /// ([`vectorcraft_doc::PatternDef::drawn_space`]). The identity outside of patterns.
    drawn_space: craft_geom::Affine,
    /// The parts of the page (or of the form or pattern cell being written) outside which what is drawn
    /// shows nothing: while opacity mask art is drawn, the box of the masked object, and while the cell
    /// of a tiling pattern is drawn in mask art, the parts of it that the fill shows. Empty where all of it
    /// can show.
    art_parts: Vec<craft_geom::Rect>,
    /// The clipping paths around what is drawn, each with its space → the space of the page (or of the
    /// form or pattern cell being written): art outside one of them shows nothing.
    art_clips: Vec<clip::ArtClip>,
    /// Brush definitions resolved as they are used.
    brushes: vectorcraft_brush::BrushLookup,
    /// Applies the live effects in brush art.
    brush_effects: vectorcraft_effects::BrushArtBaker,
    /// Separates brush colors after evaluating the stroke, outside opacity masks.
    brush_plate: Option<&'a vectorcraft_doc::BrushPlate>,
    /// Converts the colors of brush art on a composite page printed for In-RIP Separations, outside
    /// opacity masks. The art overprints as it does on other composite pages.
    pub(crate) brush_colors: Option<&'a vectorcraft_doc::BrushPlate>,
    /// Source offset removed from the geometry of the current linked file.
    mounted_origin: craft_geom::Vec2,
    /// How document space is placed on the page being written, in points. [`Self::tile_placement`]
    /// places the linked files, pattern tiles and type in it.
    page_xf: Affine,
    /// Whether the group being written is a knockout group (what its neutral children inherit).
    knockout: bool,
    /// Spot colours written with a Lab alternate ([`crate::lab_spot`]).
    lab_spots: Vec<crate::lab_spot::LabSpot>,
    /// Spot colors written with an RGB alternate ([`crate::rgb_spot`]).
    rgb_spots: Vec<crate::rgb_spot::RgbSpot>,
    /// The names of the spot swatches whose own are past [`NameLimit::PDF`].
    shortened_inks: ShortenedNames<'a>,
    /// The spot swatches written so far under such a name, which [`Writer::absorb`] warns about.
    long_inks: BTreeSet<String>,
    /// Images may ask viewers to smooth them (not in PDF/A).
    interpolate: bool,
    /// PDF 1.3 page images must be opaque. Raster edge coverage uses a clipping path.
    pdf13: bool,
    /// The transparency flattener ran on the document: a long path is not written through a soft mask of
    /// its parts, which would put transparency back in the file ([`Self::masks_parts`]). While
    /// [`Writer::page`] draws art, this is false on a page the flattener left some transparency on.
    pub flattened: bool,
    /// Whether a long path was drawn through a soft mask of its parts, or an overprinting paint in a
    /// transparency group, since [`Writer::page`] started drawing the art of a page.
    masked: bool,
    translucent_contour: bool,
    /// The file may hold PostScript calculator functions, which PDF/A forbids. Without them a
    /// conic gradient is drawn as an image, not a sweep shading ([`Self::area_paint`]), and a
    /// gradient of several inks has no DeviceN space ([`Self::spot_stops`]).
    calculators: bool,
    /// While opacity mask art, a gradient along or across a stroke, or a composite print job is
    /// written: a gradient or mesh that mixes a spot ink with colors written in RGB or Lab, or with a
    /// spot ink named for a process plate, keeps those as they show, without the ink
    /// ([`Self::spot_stops`]).
    pub(crate) shown_colors: bool,
    /// Images may have 16 bits a sample (PDF 1.5 and later); in earlier files they are written at
    /// 8 bits ([`embed`]).
    sixteen_bit: bool,
    /// Most colorants of a gradient's DeviceN space: 8 in a PDF 1.3 or 1.4 file, 32 later.
    most_colorants: usize,
    /// How images are resampled and compressed.
    compression: &'a crate::CompressionSettings,
    /// Layers whose Print option is off are written too.
    pub non_printing: bool,
    /// How colours are separated into CMYK (the colour settings' intent unless print sets one).
    pub intent: vectorcraft_color::cms::Intent,
    /// Whether each image looked at for [`Self::shows_transparency`] has see-through pixels, by the
    /// address of its bytes, which the kept image holds, and whether it is written at 16 bits.
    see_through: HashMap<(usize, bool), (vectorcraft_doc::ImageBlob, bool)>,
    /// Whether each image looked at for [`Self::clipped_in_parts`] is opaque, by the address of its
    /// bytes, which the kept image holds.
    opaque_images: HashMap<usize, (vectorcraft_doc::ImageBlob, bool)>,
    /// While [`Self::clipped_in_parts`] draws art for each part of a clipping path: how many more
    /// objects the clipping paths in that art may draw for their parts.
    repeats_left: Option<usize>,
    /// How colours are written (the Output settings; print writes them as they are).
    pub out: Arc<ColorOut>,
    /// Colours are converted to the destination (printer's marks aren't).
    convert: bool,
    /// The file goes to a route that draws it in RGB: spot and Registration colors are written as
    /// plain colors of the RGB destination, and printer's marks are converted to it too.
    pub plain_rgb: bool,
    /// With [`Self::plain_rgb`], pure CMYK black is written as RGB black.
    pub rich_black: bool,
    /// Every color is separated into the document's inks before it is converted or tagged, as the
    /// canvas draws a CMYK document: grays are black ink.
    pub ink_colors: bool,
    /// RGB colours and images of a CMYK document drawn so far.
    rgb_in_cmyk: RgbInCmyk,
    /// Text as glyph outlines; else the characters' fills are real text in embedded fonts.
    outline_text: bool,
    /// The fonts real text is written in, by face id, with their units per em; `None` for faces
    /// that can't be embedded.
    fonts: HashMap<u32, Option<(krilla::text::Font, f64)>>,
    /// Layers and sublayers are drawn as forms marked for their optional content groups
    /// ([`crate::forms`]).
    pub layers: bool,
    /// Each layer's index in [`crate::forms::pdf_layers`], by address.
    layer_index: HashMap<usize, usize>,
    /// The address of the layer whose form is being drawn.
    in_layer: usize,
    /// Where art shows on the page being drawn, in its drawing space: its paper, or the bleed box that
    /// the page is clipped to, within the clips open. No layer's form has a larger box
    /// ([`crate::forms::layer_form`]).
    paper: Rect,
    /// The document's symbols that show a placed document, once looked for ([`Exporter::places_document`]).
    symbols_placing: std::cell::OnceCell<HashSet<&'a str>>,
    /// The boxes of what the document's type paints, measured so far, by address ([`Exporter::type_box`]).
    type_boxes: std::cell::RefCell<HashMap<usize, Option<Rect>>>,
    /// A box around the parts of the document that the copies on the page being drawn show
    /// ([`writer::Sheet::shown`]). `None`: the page's whole area counts.
    shown: Option<Rect>,
    /// The size in points of a unit of the page being drawn ([`writer::Sheet::unit`]).
    page_unit: f64,
    /// The height of the page being drawn, in its units.
    page_height: f64,
    /// Overprinting fills and strokes are drawn as forms marked to overprint.
    pub overprint: bool,
    /// Whether what is drawn is in a form or a pattern cell marked to overprint: a tiling pattern filled
    /// there overprints too ([`Self::overprinted_tiles`]), and the opacity of a paint of several objects
    /// is a mask ([`Self::push_paint_opacity`]).
    tiles_overprint: bool,
    /// Whether what is drawn is the art of a brush on an overprinting stroke, and not the tiles of a pattern in it.
    brush_overprints: bool,
    /// Whether the current paint blends in place of preserving the inks below it: it has a blend mode of its
    /// own, or is in a fill, a stroke or an object of overprinting art with one.
    overprint_blends: bool,
    /// Whether a paint without ink still covers what was drawn before it: in a pattern cell that
    /// draws its objects in a knockout group, in an isolated transparency group, or in an object whose
    /// blend mode blends the inks below with themselves there.
    inkless_covers: bool,
    /// Whether what is drawn is in an overprinting paint of an object whose blend mode blends the inks below
    /// with themselves: a gradient without ink is written as a solid color there ([`Self::inkless_blend`]).
    inkless_blends: bool,
    /// Whether this export is retrying with separate forms for streams with too many resources.
    split_resources: bool,
    /// Whether what is drawn is brush art or pattern tiles in the group of an opacity: the group knocks out
    /// what is below it, so gradients and meshes there warn and are not written in their inks alone.
    gradients_in_group: bool,
    /// Set while a gradient or mesh of the brush art or pattern tiles being drawn covers earlier art of
    /// them ([`Self::gradient_covers_pieces`], [`Self::gradient_covers_tiles`]): those that do not
    /// overprint on their own warn and set every process plate, beside their spot inks
    /// ([`Self::covers_art`]), and the plates of these spot inks, which the covered art prints
    /// ([`Self::covered_spots`]).
    gradients_cover: Option<covered_spots::CoveredSpots>,
    /// The process inks (C, M, Y, K) that the overprinting gradient being drawn in slices, or the mesh
    /// being drawn in flat pieces, uses: a slice or piece that lacks one of them knocks it out, as the
    /// gradient does where the ink is 0%.
    slice_inks: [bool; 4],
    /// The overprinting gradient mesh whose flat pieces were drawn last, on their own or in other live art.
    drawn_mesh: Option<paint::DrawnMesh>,
    /// Whether the art is inside a fallback cell whose nested patterns must explicitly knock out
    /// unless they can overprint.
    tiles_knock_out: bool,
    /// How the objects in overprinting pattern tiles overlap, keyed in part by whether the page holds transparency groups.
    tile_inks: tile_inks::KnownTiles,
    /// Which patterns in such tiles, nested too deep or with too much in them, get one paint with a blend mode.
    blending_stand_ins: tile_inks::BlendingStandIns,
    /// Which patterns in see-through overprinting fills, drawn tile by tile, have tiles that blend with
    /// the art below them.
    blending_tiles: tile_inks::BlendingTiles,
    /// Overprinting characters' fills and strokes are drawn with Darken, as a separation's plate
    /// draws its overprinting fills and strokes ([`vectorcraft_doc::overprint::darken_overprints`]).
    pub darken_overprints: bool,
    /// Document Setup → Discard White Overprint as it applies to the document's paints, read from
    /// the document on first use ([`Self::paper_white`]).
    discard_white: Option<vectorcraft_doc::overprint::DiscardWhite>,
    /// An overprinting fill or stroke was drawn so.
    pub overprinted: bool,
    /// Characters with neither fill nor stroke, or whose fill is drawn as art (outlines filled
    /// with an image or pattern), were written as text in forms marked invisible.
    pub invisible: bool,
    /// Whether type objects are marked for the structure tree ([`crate::tags`]).
    pub tagging: crate::tags::Tagging,
    /// The type objects marked so far.
    pub tags: Vec<crate::tags::Tag>,
    /// The links of the page being drawn, in a tagged file: the type each one is over.
    linked: crate::tags::PageLinks,
    /// Inline graphics being drawn inside inline graphics (text in a symbol shown inline in
    /// text…): deeper ones are left out.
    inline_depth: u32,
    /// Pattern tiles being drawn inside pattern tiles ([`Self::tile_instances`]).
    pattern_depth: u32,
    /// What the pattern tiles written one by one, and the periods of tiling patterns that count
    /// ([`Self::period_copies`]), may still hold.
    pub(crate) tile_work: vectorcraft_effects::TileWork,
    /// How many copies of its art the cell of each tiling pattern holds.
    period_copies: vectorcraft_effects::PeriodCopies,
    /// The cells of tiling patterns written on the page, or on one copy of its art.
    period_cells: paint::PeriodCells,
    /// What those in knockout masks may still hold, counted apart from the others; what the others may
    /// while a knockout mask is being drawn.
    mask_tile_work: vectorcraft_effects::TileWork,
    /// What the pattern tiles in the knockout masks of knockout groups inside a knockout mask have
    /// held so far, together ([`Self::knockout_mask`]).
    nested_mask_tiles: usize,
    /// Keys of the images left out because the writer couldn't decode them
    /// ([`leaving_out_undecodable`]).
    pub left_out: HashSet<String>,
    /// The symbols whose art is being drawn for an instance, the outermost first, by the address of the
    /// art ([`Self::ends_symbol`]). Empty at the start of a pattern tile.
    open_symbols: Vec<usize>,
    /// Objects the symbol instances written held, together
    /// ([`vectorcraft_doc::MAX_SYMBOL_NODES`]).
    symbol_nodes: u64,
    /// The most [`Self::symbol_nodes`] may reach: [`vectorcraft_doc::MAX_SYMBOL_NODES`], or less
    /// while one of the copies on a sheet is drawn ([`Writer::page`]).
    pub(crate) symbol_limit: u64,
    /// Objects the symbol instances in the copies drawn in knockout masks held, together: counted
    /// apart from [`Self::symbol_nodes`], within [`vectorcraft_doc::MAX_SYMBOL_NODES`] of their own.
    mask_symbol_nodes: u64,
    /// Whether a knockout mask is being drawn: [`Self::symbol_nodes`] then counts
    /// [`Self::mask_symbol_nodes`].
    in_knockout_mask: bool,
    /// Objects the masks of the knockout group being drawn hold, those of the knockout groups
    /// inside the art they draw included.
    mask_objects: usize,
    /// Whether a knockout mask left out symbol art, or drew a knockout group without its masks,
    /// because the objects its copies may hold ran out.
    mask_art_left_out: bool,
    /// What the knockout masks of hidden layers may hold. `None` while they are being drawn.
    unshown_mask_room: Option<nodes::UnshownMaskRoom>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writable_bounds_values_the_transform_and_values_through_it() {
        let mut pdf = krilla::Document::new();
        let mut page = pdf.start_page_with(PageSettings::new(Size::from_wh(100.0, 100.0).unwrap()));
        let mut s = Surface::page(page.surface(), 100.0);
        let r = Rect::new(0.0, 0.0, 10.0, 10.0);
        assert!(writable(&s, Affine::IDENTITY, r));
        assert!(!writable(&s, Affine::IDENTITY, Rect::new(-2_147_483_649.0, 0.0, 10.0, 10.0)));
        assert!(!writable(&s, Affine::IDENTITY, Rect::new(f64::NAN, 0.0, 10.0, 10.0)));
        assert!(!writable(&s, Affine::translate((0.0, 2e9)), r));
        assert!(!writable(&s, Affine::scale(2e9), Rect::ZERO));
        // `writable` also checks the surface's own transform: with the surface moved to
        // x = MAX_COORD, a point at the origin fits and a 10 by 10 box does not.
        s.push_transform(&xf(Affine::translate((MAX_COORD, 0.0))));
        assert!(writable(&s, Affine::IDENTITY, Rect::ZERO));
        assert!(!writable(&s, Affine::IDENTITY, r));
        s.pop();
        s.finish();
        page.finish();
    }

    #[test]
    fn a_16_bit_png_at_8_bits_keeps_its_color_type_and_icc_profile() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image as CodecImage, SampleType};
        let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GRAY).unwrap().to_vec();
        let u16_samples: Vec<u16> = (0..2).flat_map(|y| (0..4).map(move |x| x as u16 * 20000 + y as u16)).collect();
        let raw_u16: Vec<u8> = u16_samples.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let mut src = CodecImage::from_raw(4, 2, ChannelLayout::Gray, SampleType::U16, raw_u16).unwrap();
        src.icc = Some(icc.clone());
        let png = craft_image_codecs::encode(&src, Format::Png, &EncodeOptions::default()).unwrap();
        assert!(png_16_bit(&png));
        let image = crate::images::decoded_image(&png, false, false, crate::images::SourceProfiles::Keep).unwrap();
        // The fixture's profile version is supported by PDF 1.5; the pixels are explicitly packed at 8 bits.
        let mut pdf = krilla::Document::new_with(krilla::SerializeSettings {
            configuration: write::configuration(PdfVersion::Pdf15, None).unwrap(),
            ..Default::default()
        });
        let mut page = pdf.start_page_with(krilla::page::PageSettings::from_wh(10.0, 10.0).unwrap());
        let mut surface = page.surface();
        surface.draw_image(image, krilla::geom::Size::from_wh(4.0, 2.0).unwrap());
        surface.finish();
        page.finish();
        let file = craft::pdf::syntax::Pdf::new(std::sync::Arc::new(pdf.finish().unwrap())).unwrap();
        use craft::pdf::syntax::object::{Array, Name, Object, Stream};
        let images: Vec<_> = file
            .objects()
            .into_iter()
            .filter_map(|o| match o {
                Object::Stream(s) if s.dict().get::<Name<'_>>(b"Subtype").is_some_and(|n| n.as_ref() == b"Image") => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(images.len(), 1);
        let written = &images[0];
        assert_eq!(written.dict().get::<u8>(b"BitsPerComponent"), Some(8));
        let colors = written.dict().get::<Array<'_>>(b"ColorSpace").unwrap();
        let mut colors = colors.flex_iter();
        assert_eq!(colors.next::<Name<'_>>().unwrap().as_ref(), b"ICCBased");
        let profile = colors.next::<Stream<'_>>().unwrap();
        assert_eq!(profile.dict().get::<u8>(b"N"), Some(1));
        assert_eq!(profile.decoded().unwrap().as_ref(), icc.as_slice());
        // Rounded to the nearest 8-bit level, as the 8-bit copy is made.
        let want: Vec<u8> = u16_samples.into_iter().map(|v| ((u32::from(v) * 255 + 32_767) / 65_535) as u8).collect();
        assert_eq!(written.decoded().unwrap().as_ref(), want.as_slice());
    }
}
