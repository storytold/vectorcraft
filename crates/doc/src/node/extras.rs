use super::attributes::ObjectAttributes;
use super::kind::NodeKind;
use super::live_shape::LiveShape;
use super::opacity::OpacityMask;
use super::{Node, NodeId, PathData};
use craft_geom::{Affine, Point, Rect};
use std::sync::Arc;

/// The clipping child and separated paint excluded from its parent's geometry effects.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClipPaintBounds {
    pub clip: NodeId,
    #[serde(deserialize_with = "super::wire::counted_list")]
    pub paint: Vec<NodeId>,
}

impl ClipPaintBounds {
    /// Whether this child supplies paint without enlarging the clipping bounds.
    pub fn excludes(&self, id: NodeId) -> bool {
        id != self.clip && self.paint.contains(&id)
    }

    /// A plain group or sublayer made solely of separated paint contributes no new reference geometry.
    /// The original paint IDs remain the source of truth. If ordinary art enters the group,
    /// it becomes a normal measured group, and ungrouping retains the original paint exclusions.
    /// A sublayer's ruler guides are not art.
    pub fn excludes_node(&self, node: &Node) -> bool {
        if node.id == self.clip {
            return false;
        }
        let only_paint = |children: &Vec<Arc<Node>>| {
            let mut art = children.iter().filter(|child| !child.is_ruler_guide()).peekable();
            art.peek().is_some() && art.all(|child| self.excludes_node(child))
        };
        self.excludes(node.id)
            || matches!(node.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. })
                && node.children().is_some_and(only_paint)
    }

    /// Match the clipping child and separated paint to their reassigned IDs.
    pub fn rename(&mut self, renamed: &std::collections::HashMap<NodeId, NodeId>) {
        let rename = |id: &mut NodeId| {
            if let Some(new) = renamed.get(id) {
                *id = *new;
            }
        };
        rename(&mut self.clip);
        self.paint.iter_mut().for_each(rename);
    }
}

/// The part an object has in the art of type that an envelope bends ([`NodeExtras::bent_type`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BentType {
    /// The group of the type's outlines. `own_paint`: how many of them the type's own fills and
    /// strokes paint, 0 to 2.
    Outlines { own_paint: usize },
    /// The outline that the type's own fills and strokes below its characters paint, or the one that
    /// those above them do.
    OwnPaint,
    /// The painted frame or path of the type.
    Frame,
}

/// What a shape in evaluated art is from ([`NodeExtras::shape_source`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShapeSource {
    /// The object it is an outline of: a number of its own for each type object, and for each path
    /// without a fill whose strokes become shapes.
    pub object: Option<u32>,
    /// It draws only strokes: a stroke outlined as a filled path, or a shape apart from the object's
    /// fills that its strokes paint.
    pub stroke: bool,
}

/// The part that a shape in evaluated art is of, among members that pass over each other
/// ([`NodeExtras::woven`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WovenPart {
    /// The number of the group of members among those that the effect has found so far.
    pub weave: usize,
    /// The index of the shape's member in that group, back to front.
    pub part: usize,
    /// Shapes of different levels do not pass over each other: the own fills and strokes of a group
    /// around the members have stacked those apart.
    pub level: usize,
}

/// The paints of a text run that a part of clipping type does not paint
/// ([`NodeExtras::hidden_text_paints`]). `Paint::None` for a paint that the part has or the run lacks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HiddenTextPaint {
    pub fill: vectorcraft_color::Paint,
    pub stroke: vectorcraft_color::Paint,
}

/// How the images that Transform effects place are counted and blended for an object in evaluated
/// art ([`NodeExtras::image_marks`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageMarks {
    /// How often the placed images around the object draw it: at least 1.
    pub draws: usize,
    /// How many placed images the object is in.
    pub images: usize,
    /// How many of [`Self::images`] are around the symbol instance, the placed document or the type with an
    /// inline graphic that shows the art the object is in ([`crate::symbol_overrides::count_images_around`]).
    pub symbol_images: usize,
    /// The indices, in order, of the Transform effects of the object that move the art a later
    /// Rasterize effect makes its image of, not the image of an earlier one.
    pub moves_art: Vec<usize>,
    /// No image that a fill's or stroke's own Rasterize effect makes is moved: the Transform effects
    /// after it move the art the image is made of.
    pub items_stay: bool,
    /// The raster effects of the object are those of its one stroke: Feather, Inner Glow and Rasterize
    /// with Create Clipping Mask cut to the outline of what the stroke paints, not to the path.
    pub cuts_to_stroke: bool,
    /// The object is a group of the art that type, a placed image or a symbol instance draws under the
    /// geometry effects around it. Its Rasterize image is made of that art, and its Transform effects
    /// place the image as they place that of the object the art is of.
    pub placed_art: bool,
    /// The blend mode that the pixels of the object's raster effects are drawn with: that of the fill
    /// or stroke the object is made of. Its shadows and glows are drawn with their own.
    pub blend: vectorcraft_color::BlendMode,
}

impl Default for ImageMarks {
    fn default() -> Self {
        Self {
            draws: 1,
            images: 0,
            symbol_images: 0,
            moves_art: Vec::new(),
            items_stay: false,
            cuts_to_stroke: false,
            placed_art: false,
            blend: Default::default(),
        }
    }
}

/// The parts of a [`Node`] that few objects have: kept out of line, so that the nodes without
/// them stay small ([`Node::extras`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeExtras {
    /// Temporary sampling exclusion: retain this source for shared 3D bounds, but omit its
    /// generated wireframe edges. Documents do not save this flag.
    pub exclude_effect_paint: bool,
    /// Source inks of an expanded mesh piece that lost its swatch link. Export diagnostics
    /// retain these through geometry changes; documents do not save them.
    pub mesh_ink_sources: crate::PaintSources,
    /// Export preparation kept the lobes of a stroke baked into this artwork.
    /// Documents do not save this flag.
    pub baked_stroke_lobes: bool,
    /// Which run of an effect or projection linked the object's unlinked opacity mask for its time,
    /// so that the mask of a graph's design copy follows the art. Copies keep it, also those
    /// without ids. Documents do not save it.
    pub design_mask_link: Option<std::num::NonZeroUsize>,
    /// While an effect runs on art whose masked objects share ids: whether a Transform effect's
    /// copies of the art of the object's opacity mask copy it whole, read before the first effect.
    /// Copies keep it. Documents do not save it.
    pub mask_copied_whole: Option<bool>,
    /// While an effect runs on the art of a group: this group is what one path, image or symbol
    /// instance draws with its own geometry and 3D effects. A Transform effect treats it as that object: it
    /// copies an image, a symbol instance ([`Self::drawn_instance`]), and a path with a linked
    /// opacity mask, whole, mask included, and without copies it scales its raster
    /// effects and moves its SVG filters. Copies keep it. Documents do not save it.
    pub drawn_object: bool,
    /// With [`Self::drawn_object`]: the object is a symbol instance, whose pieces have the ids of its
    /// symbol's art. Copies keep it. Documents do not save it.
    pub drawn_instance: bool,
    /// This node is a Transform effect copy of a template layer or one of its descendants.
    /// ID repair clears the mark and gives eligible copies new IDs so the source keeps its own.
    /// Documents do not save the mark.
    pub effect_copy: bool,
    /// While the images that Transform effects place are measured, drawn or exported: how often those
    /// around this object draw it, and which of its Transform effects place none. Copies keep it.
    /// Documents do not save it, and nothing in a document sets it.
    pub image_marks: Option<Box<ImageMarks>>,
    /// While a group's effects run on the art for clicks: this group holds an object that keeps its 3D
    /// effect and, last, the art that effect draws. The effects around it take only that art into their
    /// reference box. Copies keep it. Documents do not save it.
    pub measured_by_last: bool,
    /// While effects run on art: this group holds an object and, last, the crop marks that it carries,
    /// also where the objects of the art have the id 0. Copies keep it. Documents do not save it.
    pub carries_marks: bool,
    /// The object, with a painted fill or stroke that has geometry effects of its own, or the part of
    /// it that has its fills, is drawn or measured without its Crop Marks: its raster effects still run
    /// around all the copies that a Transform effect makes, as with the marks. Copies keep it.
    /// Documents save it, as the fills that an import makes objects of their own have no marks to tell it by.
    pub copies_together: bool,
    /// On the box that the Crop Marks of clipping type with inline graphics go around
    /// ([`Node::clip_paint`]): that type, to measure how far its graphics paint past the box in a
    /// document. On clipping type without letters that is outlined without its fills and strokes: the type
    /// with those that its Crop Marks go around. Copies keep it. Documents do not save it.
    pub marks_around: Option<std::sync::Arc<Node>>,
    /// On a group of a clipping path's pieces, or one in it, that keeps only some of its fills and
    /// strokes ([`Node::with_whole_pieces`]): that group with all of them, whose bounds the effects of
    /// this one use in place of its own. Copies keep it. Documents do not save it.
    pub measured_as: Option<std::sync::Arc<Node>>,
    /// While print outlines characters: the pieces that this group holds are told by the ids they shared
    /// before print gave them ids of their own. They are a copy and the crop marks it carries, or a clip
    /// group and what its clipping type paints beside it. That clip group has the flag too. Copies keep
    /// it. Documents do not save it.
    pub told_pieces: bool,
    /// While art is evaluated: this object with the id 0 is a piece that its id would tell from the
    /// members of the group around it. Unrelated objects that live objects make share the id 0. It is
    /// - a group that holds a clip group and what its clipping path paints beside it, or that clip group;
    /// - what an own fill or stroke of the group paints, and each shape in it;
    /// - the crop marks beside a copy of an object;
    /// - an object in the group that holds its own art, such as the image that a Transform effect places.
    ///
    /// An object with an id of its own does not use the flag. Copies keep it. Documents do not save it.
    pub clip_apart: bool,
    /// While art is evaluated: this group with the id 0 holds what the 3D effects of one object draw, its
    /// faces and shadows. They are pieces of that object and not members of a group. An object with an id
    /// of its own does not use the flag. Copies keep it. Documents do not save it.
    pub solid_art: bool,
    /// While a Pathfinder operation makes the art of symbols: the names of the symbols, outermost
    /// first, whose art this symbol instance is in, for an instance drawn after the effects around it.
    /// Copies keep them. Documents do not save them.
    pub inside_symbols: Option<std::sync::Arc<[String]>>,
    /// While an effect runs on the art of a group: the effect left this object as it was, with all in
    /// it, for example past the limits on the art. The run takes the mark off. Documents do not save it.
    pub kept_shape: bool,
    /// While a Pathfinder operation or an effect makes the art that an envelope bends: this group is
    /// the flat art of a symbol instance in perspective, which is drawn through this map
    /// ([`Node::projection`]). The envelope draws the art through the map before it bends it, and
    /// clears the mark. Documents do not save it.
    pub flat_of: Option<Box<craft_geom::Homography>>,
    /// The shared Global Edit grid token and this mesh's current linear frame.
    /// Undo snapshots keep them until the grid changes or loses its affine frame. Files omit them.
    pub mesh_grid: Option<(u64, Affine)>,
    /// The Global Edit session, its expansion model, and this expanded group's own ID.
    /// Undo snapshots keep this identity through piece edits. Files omit it.
    pub expanded_mesh_session: Option<(u64, NodeId, NodeId)>,
    /// Opacity mask (Transparency panel). Its art lives here, outside the layer tree.
    pub mask: Option<Box<OpacityMask>>,
    /// During AI import, this is the root art of an unlinked mask in the layer's reduced units.
    /// Documents do not save this flag.
    pub compact_unlinked_mask: bool,
    /// During AI import, this group is the drawn steps of a blend that waits to become live, and these are
    /// the bounds of the live blend. Area type keeps out of them. Documents do not save them.
    pub blend_box: Option<Rect>,
    /// During AI import, the id that the linked image of a placed file was read under. Copies keep it, also
    /// those with ids of their own, so what the import knows of the placed file goes for them too.
    /// Documents do not save it.
    pub placed_image: Option<NodeId>,
    /// Image Trace object: `{preset, params, view?, split?}` it was traced with (the Image Trace
    /// panel shows them; `view` is its [`crate::TraceView`] id, absent for the tracing result, and
    /// `split` the Split view's divider, [`crate::TraceView::split_of`]).
    pub trace: Option<Box<serde_json::Value>>,
    /// Object → Text Wrap: area type below this object (in the same layer) flows around it.
    pub wrap: Option<crate::text::TextWrap>,
    /// Number of an EPS-generated page layer while its name remains automatic.
    pub auto_layer_name: Option<u64>,
    /// Graph object: the group's children are generated from this spec (Object → Graph).
    pub graph: Option<Box<crate::graph::GraphSpec>>,
    /// Index of the graph series this generated group belongs to. Axes, the legend and other
    /// children leave it unset, so a series named "Legend" or "Axes" is not mistaken for them.
    pub series_index: Option<u32>,
    /// This group holds a graph's generated axes.
    pub graph_axes: bool,
    /// This object is a generated copy of a graph column or marker design.
    pub graph_design_art: bool,
    /// A generated Filled Lines band (`Some(true)`) or another path in its series (`Some(false)`).
    pub filled_line: Option<bool>,
    /// Marks glyph outlines of type. Transform also marks copies of the outlines.
    /// Reshaping uses the group bounds for its gradients. It uses separate bounds when
    /// the group has gradient-bearing children and each is marked or holds type copies.
    /// Inline graphics are excluded.
    pub type_outlines: bool,
    /// Child indices of the appearance rows under the characters in temporary raster effect art.
    /// The range starts after any painted type frame. Documents do not save it.
    pub type_rows_below: std::ops::Range<usize>,
    /// The group holds the art of one inline graphic in a group of type's glyph outlines
    /// ([`Self::type_outlines`]): effects on the type measure its letters without it, its placed
    /// gradients follow its own paths, and Outline view draws it hollow. Documents do not save
    /// this flag.
    pub inline_art: bool,
    /// The group holds the art of a symbol instance that a Pathfinder operation works on: the own
    /// fills and strokes of the groups around it do not paint it, as they do not paint the
    /// instance. Or the object is a piece of a clipping path that is over the clipped art only for
    /// Crop Marks to go around it ([`Node::clip_paint`]), which those do not paint either. Documents
    /// do not save this flag. That of [`Self::instance_art`] they do.
    pub operand_instance: bool,
    /// The object is a piece of a clipping path that [`Self::operand_instance`] keeps the fills and
    /// strokes of the groups around it off when they are drawn. Those Crop Marks go around count along it
    /// ([`crate::StrokeLayer::measure_for_marks`]). Documents do not save this flag.
    pub measured_piece: bool,
    /// The outline of characters without a paint beside a type path whose own effects change its shape, in
    /// art made to measure Crop Marks: the marks leave it out unless a group around the type paints it. On a
    /// group: the art of a symbol instance that an envelope bends, whose characters the groups around the
    /// envelope do not paint. Documents do not save this flag.
    pub unpainted_letters: bool,
    /// A group of type converted to outlines ([`Self::type_outlines`]) that shares its id with
    /// live type, as generated art can make it: Outline view draws it hollow while the glyph
    /// outlines that effects make of the live type draw filled. The renderer sets it on the copy
    /// it draws; documents do not save it.
    pub converted_type: bool,
    /// A filled path that was a stroke, in temporary art: a text stroke on the print copy, or a
    /// stroke that an Envelope with Distort Appearance outlines in a symbol's art. Inherited symbol
    /// effects still use the stroke row after an Envelope maps this path. Documents do not save
    /// this flag.
    pub outlined_text_stroke: bool,
    /// Art that type paints as a clipping path, in the temporary art of a symbol instance: the
    /// effects of the instance's fill and stroke do not go on it. Documents do not save this flag.
    pub clip_type_paint: bool,
    /// What this shape is from, while an Effect › Pathfinder effect that removes strokes evaluates
    /// its members. Copies keep it. Documents do not save it.
    pub shape_source: Option<ShapeSource>,
    /// The group or layer that this object paints one fill or stroke of, in art evaluated for a writer
    /// that draws the outlines several of them share once. Copies keep it. Documents do not save it.
    pub paint_row_of: Option<NodeId>,
    /// An open outline that an Effect › Pathfinder › Outline left, while an operation around its group
    /// takes shapes: a fill of the group fills it. Copies keep it. Documents do not save it.
    pub open_outline: bool,
    /// The members of Intertwines that this shape is part of, from the innermost Intertwine out, while an
    /// Effect › Pathfinder effect takes members that pass over each other. Copies keep it. Documents do
    /// not save it.
    pub woven: Vec<WovenPart>,
    /// The fills of clipping type ([`Node::clip_paint`]) whose characters' strokes have no paint and
    /// only give an Outline Stroke effect their settings, or a Warp or Twist with stroke bounds their
    /// reach: its glyph outlines get a hidden stroke for each character with a stroke weight above 0.
    /// Documents do not save this flag.
    pub hidden_text_strokes: bool,
    /// The paints that the fills or the strokes of clipping type ([`Node::clip_paint`]) do not paint, for
    /// each run, when a live-effect plug-in of the type is given them: its glyph outlines get them as
    /// hidden fills and strokes. Empty otherwise. Documents do not save them.
    pub hidden_text_paints: Vec<HiddenTextPaint>,
    /// An image drawn without smoothing: each pixel of the picture takes the color of the image
    /// pixel nearest to it (an envelope's distorted image with Envelope Options › Anti-Alias off,
    /// a coarse image of an EPS or a PDF, [`crate::coarse_images`]). A colorized image drawn reduced is
    /// smoothed all the same.
    pub pixelated: bool,
    /// Editable Shaper composition; the original art is retained in its source child.
    pub shaper: Option<Box<crate::shaper::ShaperSpec>>,
    /// The [`crate::GraphicStyle::id`] last applied to this object. It stays linked while it keeps
    /// that style's look: editing its appearance or transparency breaks the link.
    pub graphic_style: Option<u32>,
    /// Attributes panel: centre point display, image map, URL and note (`None`: all defaults).
    pub attrs: Option<Box<ObjectAttributes>>,
    /// Object → Slice → Make: the object is an object slice (its slice follows its bounds) with
    /// these options.
    pub slice: Option<Box<crate::SliceOptions>>,
    /// Object › Perspective: the perspective grid plane the object is attached to.
    pub perspective: Option<Box<crate::PerspectiveAttachment>>,
    /// Dimension object: the live measurement it draws; its ordinary group children hold its
    /// exportable appearance (Object › Dimensions, the Dimension tool).
    pub dimension: Option<Box<crate::dimension::Dimension>>,
    /// Object › Mockup: the group is a photo and the artwork laid on this surface of it.
    pub mockup: Option<Box<crate::mockup::MockupSpec>>,
    /// The path endpoints linked to ports on other objects, with the routing rule.
    pub connector: Option<crate::connector::Connector>,
    /// Local axes for generic path and compound ports, preserving shear and handedness across bounding-box resets.
    pub port_frame: Option<craft_geom::Affine>,
    /// The straight segment's local vector from first to last anchor before its frame became singular.
    pub port_segment_delta: Option<craft_geom::Vec2>,
    /// Flare object: the settings its group was drawn with (the Flare tool); its ordinary group
    /// children hold its art.
    pub flare: Option<Box<crate::flare::FlareSpec>>,
    /// Object › Intertwine: as a member of an Intertwine group, the area (document coordinates,
    /// filled non-zero) where this object is drawn over the group's other members.
    pub intertwine: Option<Box<PathData>>,
    /// Object › Intertwine: as a member of an Intertwine group, the areas (document coordinates,
    /// filled non-zero) where this object is drawn over members that are themselves drawn over
    /// others there. Item `k` is the area of tier `k + 2`; [`NodeExtras::intertwine`] is tier 1
    /// (see [`crate::intertwine`]).
    pub intertwine_tiers: Vec<PathData>,
    /// Live Paint group: its Gap Options (Object › Live Paint › Gap Options), which mark it as one under
    /// any name. `None`: the defaults, on a group known by its name.
    pub live_paint_gaps: Option<Box<crate::live_paint::GapOptions>>,
    /// Object › Objects on Path: the group's path and the objects attached to it (see
    /// [`crate::objects_on_path`]).
    pub objects_on_path: Option<Box<crate::objects_on_path::ObjectsOnPath>>,
    /// A grayscale or 1-bit image's fill color (`paint.setFill` on the image): a solid paint that
    /// colorizes it. Each pixel is drawn in this color, as opaque as the pixel is dark, so white
    /// pixels are transparent (unless [`Self::colorize_opaque`]). `None`: the image shows its own
    /// pixels.
    pub colorize: Option<Box<vectorcraft_color::Paint>>,
    /// Attributes panel › Overprint Fill on a colorized image: its color prints over the inks
    /// below instead of knocking them out. It counts only while [`Self::colorize`] is set
    /// ([`crate::Node::colorize_overprints`]).
    pub colorize_overprint: bool,
    /// A colorized image that is opaque, as a PDF image in one ink is: each pixel is the
    /// [`Self::colorize`] color at the tint the pixel's darkness gives, over paper white, so white
    /// pixels knock out what is below instead of being clear. It counts only while
    /// [`Self::colorize`] is set ([`crate::Node::colorize_opaque`]).
    pub colorize_opaque: bool,
    /// An opaque colorized image ([`Self::colorize_opaque`]) that Object › Flatten Transparency
    /// made opaque to keep its overprint: with Overprint Preview off the canvas draws its white
    /// pixels clear, as it drew them before. Printing and export keep it opaque. It counts only
    /// while the image is opaque and overprints ([`crate::Node::colorize_clear_on_screen`]).
    pub colorize_clear_on_screen: bool,
    /// Pathfinder panel › Make Compound Shape: this group is a compound shape
    /// ([`Node::is_compound_shape`], [`crate::compound_shape`]).
    pub compound_shape: bool,
    /// As a member of a compound shape, how this object combines with the members below it.
    pub shape_mode: crate::ShapeMode,
    /// As an instance of a dynamic symbol, its own appearance changes to objects of the symbol's
    /// art (see [`crate::symbol_overrides`]); empty for none.
    pub symbol_overrides: Vec<crate::SymbolOverride>,
    /// As a symbol instance, a multiplier for stroke weights, dash lengths and dash offsets in
    /// the symbol's art ([`Node::art_stroke_scale`]). Character strokes scale with the instance's
    /// transform alone. Scaling the instance with Scale Strokes & Effects multiplies this factor
    /// by the transform's mean scale while General › Scale Strokes in Symbol Instances is on.
    /// `None` uses a factor of 1.
    pub art_stroke_scale: Option<f64>,
    /// Generated Repeater color, applied when symbol artwork is resolved. Kept separate from
    /// ordinary symbol staining so gradient paints follow direct copies too.
    pub repeater_color: Option<Box<vectorcraft_color::Paint>>,
    /// The source stroke paints of this instance's overrides, in the same order, while drawing
    /// a print plate. Brush evaluation needs these before it can separate the resulting colors.
    pub plate_override_strokes: Option<Box<[Option<vectorcraft_color::Paint>]>>,
    /// The source fill paints of this instance's overrides, in the same order, while drawing
    /// a separation plate, for the color glyphs in its art.
    pub plate_override_fills: Option<Box<[Option<vectorcraft_color::Paint>]>>,
    /// The source stain for Separations Preview, which brushed strokes and color glyphs in the art
    /// keep. On another key of a blend this holds the source fill, which mixes into the stain of its
    /// steps.
    pub plate_stain: Option<Box<vectorcraft_color::Paint>>,
    /// The source [`Self::repeater_color`] when this instance's colors have been separated for a
    /// print plate. Brush evaluation separates it for the sampled brush strokes.
    pub plate_repeater_color: Option<Box<vectorcraft_color::Paint>>,
    /// As the root of a symbol's art that overprints, in a document prepared for Overprint Preview,
    /// Separations Preview or output with simulated overprints: how its overprints were prepared, for the
    /// instances that repaint it. Documents do not save it.
    pub overprint_judge: Option<crate::overprint::OverprintJudge>,
    /// In a document prepared for Separations Preview, what happens to the overprinting paints without ink in the
    /// art made from this object, where its surroundings decide. Documents do not save it.
    pub inkless_overprints: Option<crate::overprint::InklessOverprints>,
    /// Source and rebased stroke geometry for brush seeds in mounted output.
    pub mounted_stroke_path: Option<std::sync::Arc<(craft_geom::BezPath, craft_geom::BezPath)>>,
    /// Original transform of text and symbol instances in mounted output.
    pub mounted_source_xf: Option<craft_geom::Affine>,
    /// Source artwork for live geometry evaluated before the writer rebases it.
    pub mounted_live_source: Option<std::sync::Arc<Node>>,
    /// As an envelope with margins in Edit Contents, the margins its strokes gave when Edit Contents
    /// began ([`crate::live::EnvelopeOptions::bounds_margin`]).
    pub envelope_edit_margin: Option<[f32; 4]>,
    /// Transform panel › Align to Pixel Grid: the path's or compound path's horizontal and vertical
    /// segments stay on the pixel grid when it is transformed.
    pub pixel_aligned: bool,
    /// Image Tools › Color Mask: the colors an image hides while its pixels stay as they are
    /// ([`crate::color_mask`]).
    pub color_mask: Option<Box<crate::color_mask::ColorMask>>,
    /// A piece of an image a raster mesh warp cut up ([`crate::live::mesh_warp_image`]): in a
    /// knockout group its knockout shape is the whole area of its triangle, not only where the
    /// image is opaque ([`Node::knockout_outline`]).
    pub warp_piece: bool,
    /// As a warp piece, the corners of the triangle it was cut with, as fractions of the width and height
    /// of its image. The triangle reaches past the piece's cell of the image, and past the image itself
    /// at its edge. `None` for a piece of a file that does not hold it ([`crate::live::cut_outline`]).
    pub warp_outline: Option<[[f32; 2]; 3]>,
    /// A group of the pieces a clipping path's fills and strokes draw once their geometry effects
    /// are applied, one path or compound path per fill and stroke, or of the painted frames of one story:
    /// as the clipping path of a clip group it paints those pieces as the path or the type paints its
    /// fills and strokes ([`Node::clip_paint`]).
    pub clip_pieces: bool,
    /// As a group made the clipping path of a clip group by Object › Clipping Mask › Make: it clips
    /// to where all of its visible members overlap, not to their union ([`Node::clip_area`]).
    /// Groups without it, such as imported ones, clip to their union.
    pub clip_intersect: bool,
    /// Marks a clip group made by Object › Clipping Mask › Make as eligible for Release to take
    /// apart and put its members back where it was. Groups with settings of their own, or without
    /// this mark (such as imported ones), stay as plain groups after Release.
    pub clip_wrapper: bool,
    /// The frame and strokes excluded from geometry bounds when clipping type becomes outlines.
    pub clip_paint_bounds: Option<Box<ClipPaintBounds>>,
    /// As an image after Perspective Distort or Free Distort, where its pixel rectangle's corners
    /// (top left, top right, bottom right, bottom left in pixel space) stand on the page when they
    /// do not make a parallelogram, which its transform alone could place ([`crate::image_quad`]).
    pub image_quad: Option<Box<[Point; 4]>>,
    /// A CMYK image whose inks show through the CMYK ICC profile its file embeds instead of the
    /// document's: one a document took in, from any file format, while Color Settings' CMYK policy
    /// was Preserve Embedded Profiles. Its inks and profile are kept as the file has them;
    /// separations and exports of its inks are unchanged. Unset, for an image without a usable
    /// embedded profile, and in a CMYK document, its inks show through the document's CMYK profile
    /// (the working one when it has none).
    pub embedded_profile: bool,
    /// Generated art object: the generator plug-in and parameters its group's children were drawn
    /// with (`plugin.generate`); its ordinary group children hold its art ([`crate::generated`]).
    pub generated: Option<Box<crate::generated::GeneratedArt>>,
    /// Marked as the clipping path of the clip group or clipping layer that holds it, for an object
    /// whose kind has no mark of its own: a compound path, type, or a group of the pieces a clipping
    /// path's effects draw (a path keeps it in its kind). Read and set with
    /// [`Node::is_clipping_path`] and [`Node::set_clipping_path`]. Files don't write it.
    pub clipping: bool,
    /// The group holds the copies of a distorted Repeater and carries its boundary's effects. Only
    /// art expanded with [`crate::live::Hooks::mark_repeater_copies`] has the mark; documents do not
    /// save it.
    pub repeater_copies: bool,
    /// The group holds the art of a symbol instance, and the own fills and strokes of the groups and
    /// layers around it paint nothing for it, as for the instance. Live evaluation marks the art of an
    /// instance that an envelope bends. Print marks the art that takes the place of an instance outside
    /// an envelope. Documents do not save the mark.
    pub symbol_art: bool,
    /// The clip group is the copy of a raised member of an Intertwine, which is drawn but adds no
    /// shapes to a compound shape or a live Pathfinder effect around it. The effect takes from it where
    /// the member is raised ([`crate::intertwine::raised_runs`]). Art expanded under
    /// [`crate::intertwine::MarkRaised`] has the mark. Documents save it, for the copies that Expand
    /// leaves in a compound shape or in a group with a Pathfinder effect.
    pub raised_copy: bool,
    /// The group holds the flat pieces of one object with a visible 3D effect: type as its outlines, a
    /// path with a pattern fill as its tiles, a blend as its keys and steps, an envelope as its bent
    /// art, a repeat as its copies, or another live object as its art. The object's Pathfinder effects
    /// combine the faces built from the pieces, and leave the pieces apart when none can be built.
    /// Documents do not save it.
    pub object_pieces: bool,
    /// The object is the outlines of type that an envelope bends, or one of them. A 3D effect builds
    /// the faces of the group as those of one object, as it does for the type outside an envelope.
    /// Documents do not save it.
    pub bent_type: Option<BentType>,
    /// The clip group holds the tiles of a pattern fill that an envelope bent. Only art expanded
    /// with [`crate::live::Hooks::mark_pattern_tiles`] has the mark; documents do not save it.
    pub pattern_tiles: bool,
    /// Whether the meshes of a 3D effect show the gradients, the freeform gradients and the patterns
    /// that paint this path in one color each: a piece that a clipping path left of a shape does not
    /// tell where they are on that shape. Only the pieces that meshes are built from have the marks;
    /// documents do not save them.
    pub mesh_one_color: [bool; 3],
    /// The group holds the art given in place of a symbol instance. Pathfinder operations draw
    /// its paths with the group's opacity and blend mode, as they do an instance's. Expand Envelope
    /// keeps such groups in the document, so files save it.
    pub instance_art: bool,
    /// As a placed document in the art that another one shows, what the Transform effects around it
    /// and its own do to its art: the linear part of their map in the other document's file and of
    /// their map where that file is placed, both in this object's own coordinates, and the latter in
    /// the document's coordinates. Live evaluation sets it ([`crate::placed_document::FileArt::around`]).
    /// It stays on a placed document in art that was made editable, so files save it. An edit after
    /// which no Transform effects around the object make the last map drops it.
    pub placed_around: Option<Box<[Affine; 3]>>,
    /// As an object that a Repeat or a blend of a placed file copies, the key of that file
    /// ([`crate::StrokeLayer::brush_placement`]): the copies keep the
    /// [`crate::StrokeLayer::brush_space`] of the file's strokes. Documents do not save it.
    pub laid_out_in: Option<std::sync::Arc<str>>,
    /// The box that a path stands for where the box that 9-slice guides cut is measured, when it is
    /// not the box of the path: the guide path that [`crate::Document::without_template_sublayers`]
    /// leaves in a template layer has it for the art that is hidden in the symbols the layer showed.
    /// Documents do not save it.
    pub slicing_box: Option<Rect>,
    /// The object that a Repeat measures in place of this one to lay out its copies, and whose name
    /// matches it to an area of a Template. A Repeat measures a symbol instance as a square and type by
    /// its layout box, not by the art they draw ([`Node::geometric_bounds`]). An object of a Repeat's
    /// source in which art replaced type or symbol instances has the object with them here, and the guide
    /// path that stands for a template layer has the layer. Transforms move it with this object, so
    /// turned art has the box of the turned object. A clone keeps it, and the copies that the Repeat
    /// expands to do not. Documents do not save it.
    pub laid_out_as: Option<std::sync::Arc<Node>>,
    /// The box that the freeform gradients painting this path fit, when it is not the box of the
    /// path: a piece that a clipping path leaves of a shape has the box of the whole shape, by whose
    /// size the gradient's points spread. A 3D effect sets it on the pieces its meshes are built
    /// from; documents do not save it.
    pub gradient_box: Option<Rect>,
    /// For a piece that a clipping path leaves of a shape, the whole shape with the one fill or
    /// stroke that paints the piece, when its gradient follows the outline: a contour gradient, or
    /// one along or across a stroke. A 3D effect sets it on the pieces its meshes are built from;
    /// documents do not save it.
    pub gradient_art: Option<std::sync::Arc<Node>>,
}

/// No extras: what [`Node::extras`] gives for a node without any.
pub(super) static NO_EXTRAS: NodeExtras = NodeExtras {
    exclude_effect_paint: false,
    mesh_ink_sources: None,
    baked_stroke_lobes: false,
    design_mask_link: None,
    mask_copied_whole: None,
    drawn_object: false,
    drawn_instance: false,
    effect_copy: false,
    image_marks: None,
    measured_by_last: false,
    carries_marks: false,
    copies_together: false,
    marks_around: None,
    measured_as: None,
    told_pieces: false,
    clip_apart: false,
    solid_art: false,
    inside_symbols: None,
    kept_shape: false,
    flat_of: None,
    mesh_grid: None,
    expanded_mesh_session: None,
    mask: None,
    compact_unlinked_mask: false,
    blend_box: None,
    placed_image: None,
    trace: None,
    wrap: None,
    auto_layer_name: None,
    graph: None,
    series_index: None,
    graph_axes: false,
    graph_design_art: false,
    filled_line: None,
    type_outlines: false,
    type_rows_below: 0..0,
    inline_art: false,
    operand_instance: false,
    measured_piece: false,
    unpainted_letters: false,
    converted_type: false,
    outlined_text_stroke: false,
    clip_type_paint: false,
    shape_source: None,
    paint_row_of: None,
    open_outline: false,
    woven: Vec::new(),
    hidden_text_strokes: false,
    hidden_text_paints: Vec::new(),
    pixelated: false,
    shaper: None,
    graphic_style: None,
    attrs: None,
    slice: None,
    perspective: None,
    dimension: None,
    mockup: None,
    connector: None,
    port_frame: None,
    port_segment_delta: None,
    flare: None,
    intertwine: None,
    intertwine_tiers: Vec::new(),
    live_paint_gaps: None,
    objects_on_path: None,
    colorize: None,
    colorize_overprint: false,
    colorize_opaque: false,
    colorize_clear_on_screen: false,
    compound_shape: false,
    shape_mode: crate::ShapeMode::Add,
    symbol_overrides: Vec::new(),
    art_stroke_scale: None,
    repeater_color: None,
    plate_override_strokes: None,
    plate_override_fills: None,
    plate_stain: None,
    plate_repeater_color: None,
    overprint_judge: None,
    inkless_overprints: None,
    mounted_stroke_path: None,
    mounted_source_xf: None,
    mounted_live_source: None,
    envelope_edit_margin: None,
    pixel_aligned: false,
    color_mask: None,
    warp_piece: false,
    warp_outline: None,
    clip_pieces: false,
    clip_intersect: false,
    clip_wrapper: false,
    clip_paint_bounds: None,
    image_quad: None,
    embedded_profile: false,
    generated: None,
    clipping: false,
    repeater_copies: false,
    symbol_art: false,
    raised_copy: false,
    object_pieces: false,
    bent_type: None,
    pattern_tiles: false,
    mesh_one_color: [false; 3],
    instance_art: false,
    placed_around: None,
    laid_out_in: None,
    slicing_box: None,
    laid_out_as: None,
    gradient_box: None,
    gradient_art: None,
};

impl NodeExtras {
    /// True when no extras are set or only the connector port axes are set. Scaling, turning, or
    /// shearing most paths sets [`Self::port_frame`]. Flattening a straight path also sets
    /// [`Self::port_segment_delta`]. Neither field draws anything.
    pub fn only_ports(&self) -> bool {
        *self == NodeExtras { port_frame: self.port_frame, port_segment_delta: self.port_segment_delta, ..NodeExtras::default() }
    }
}

/// A node's [`NodeExtras`], if it has any ([`Node::extras`]). Extras that are all unset equal
/// none.
#[derive(Clone, Debug, Default)]
pub struct Extras(pub(crate) Option<Box<NodeExtras>>);

impl Extras {
    fn get(&self) -> &NodeExtras {
        self.0.as_deref().unwrap_or(&NO_EXTRAS)
    }
}

impl PartialEq for Extras {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a == b,
            _ => self.get() == other.get(),
        }
    }
}

impl Node {
    /// The rarely set parts of this node (all unset when it has none).
    #[inline]
    pub fn extras(&self) -> &NodeExtras {
        self.extras.get()
    }

    /// The rarely set parts of this node, to change: they are allocated when one is first written to,
    /// and extras left all unset are let go when the change is done (the guard dropped).
    #[inline]
    pub fn extras_mut(&mut self) -> ExtrasMut<'_> {
        ExtrasMut { slot: &mut self.extras.0 }
    }

    /// The rarely set parts of this node, if it has any: to change what is there in place.
    #[inline]
    pub fn extras_if_any(&mut self) -> Option<&mut NodeExtras> {
        self.extras.0.as_deref_mut()
    }

    /// Give this object, which takes the place of `from`, the text wrap options of `from`, so area
    /// type goes on wrapping around it. The options stay on one object: the parts made of a path,
    /// compound path, type, image or gradient mesh lose the copies they hold. What a group or live
    /// object holds keeps its own. Art of a symbol instance or placed document that has wrap objects
    /// inside and no options itself goes without the options, which would stop those objects from
    /// moving type. Options that the art itself has are replaced, and what it holds keeps its own. An
    /// object whose outline is over [`crate::text::MAX_TAKEN_WRAP`] and larger than that of `from` has none,
    /// not even options it held already, and its parts lose their copies in the same way. Nothing
    /// changes when `from` has no text wrap. Returns whether the outline limit drops the options.
    #[must_use = "a command warns when the outline limit drops the options"]
    pub fn take_text_wrap(&mut self, from: &Node) -> bool {
        self.take_text_wrap_sized(from, crate::text::wrap_outline_units)
    }

    /// [`Self::take_text_wrap`] with the size of this object's outline as `units` gives it, for an object
    /// that still changes.
    #[must_use = "a command warns when the outline limit drops the options"]
    pub fn take_text_wrap_sized(&mut self, from: &Node, units: impl FnOnce(&Node) -> usize) -> bool {
        if from.extras().wrap.is_none() {
            return false;
        }
        let size = units(self);
        let too_large = size > crate::text::MAX_TAKEN_WRAP && size > crate::text::wrap_outline_units(from);
        match from.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Image(_) | NodeKind::Mesh(_) => {
                if self.holds_text_wrap() {
                    self.clear_text_wrap();
                }
            }
            NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) if self.extras().wrap.is_none() && self.holds_text_wrap() => return false,
            _ => {}
        }
        self.extras_mut().wrap = from.extras().wrap.filter(|_| !too_large);
        too_large
    }

    /// Move the text wrap options that the shown objects in this live object or compound path all
    /// have to the object itself, so area type wraps around it and they are in the document once
    /// ([`Self::move_text_wrap`]). The boundary of a Repeater does not count. Nothing changes when
    /// the object has options already.
    pub fn gather_text_wrap(&mut self) {
        if self.extras().wrap.is_some() {
            return;
        }
        let boundary = usize::from(self.repeater_boundary().is_some());
        let sources = self.children().map_or(0, Vec::len).saturating_sub(boundary);
        // Measuring a Repeater lays out its copies, so it waits until there are options to move.
        let shared = |sources: &[Arc<Node>]| shared_text_wrap(sources, shows_only_guides(sources));
        if self.children().is_none_or(|children| shared(&children[..sources]).is_none()) {
            return;
        }
        let units = crate::text::wrap_outline_units(self);
        let Some(children) = self.children_mut() else { return };
        let wrap = Self::move_text_wrap(units, &mut children[..sources]);
        self.extras_mut().wrap = wrap;
    }

    /// Take the text wrap options that the shown objects of `sources` other than guides all have off
    /// them, for the object made of them, whose outline is `units` large ([`crate::text::wrap_outline_units`]).
    /// `None`, with `sources` as they are, when the options differ, when one has none, or when either
    /// the new object or the sources together have an outline that is over
    /// [`crate::text::MAX_TAKEN_WRAP`] and larger than the other's. The options of what a group
    /// holds do not count as the group's. An object without an outline, made only of guides, takes theirs.
    pub fn move_text_wrap(units: usize, sources: &mut [Arc<Node>]) -> Option<crate::TextWrap> {
        let guides = units == 0 && shows_only_guides(sources);
        let wrap = shared_text_wrap(sources, guides)?;
        let all = shown_outline_units(sources.iter().map(Arc::as_ref));
        if !wrap_fits(units, all) || !wrap_fits(all, units) {
            return None;
        }
        for n in sources.iter_mut().filter(|n| counts_for_wrap(n, guides)) {
            Arc::make_mut(n).extras_mut().wrap = None;
        }
        Some(wrap)
    }

    /// The text wrap options this object gives each shown object of `objects`, which take its place:
    /// its own, unless their outlines together are over [`crate::text::MAX_TAKEN_WRAP`] and larger
    /// than its own.
    pub fn text_wrap_to_give<'a>(&self, objects: impl IntoIterator<Item = &'a Node>) -> Option<crate::TextWrap> {
        let wrap = self.extras().wrap?;
        // Measuring a live object goes through all it holds, so it waits until the size matters.
        let units = shown_outline_units(objects);
        (units <= crate::text::MAX_TAKEN_WRAP || units <= crate::text::wrap_outline_units(self)).then_some(wrap)
    }

    /// `n` with the text wrap options `wrap` when there are some and it is shown, else as it is.
    pub fn with_text_wrap(n: &Arc<Node>, wrap: Option<crate::TextWrap>) -> Arc<Node> {
        let mut n = Arc::clone(n);
        if wrap.is_some() && n.visible {
            Arc::make_mut(&mut n).extras_mut().wrap = wrap;
        }
        n
    }

    /// Whether `n`, which leaves this object, takes its text wrap options when it has some to give: a shown
    /// object does. A guide, or an object that holds only guides, takes them only from an object that holds
    /// only guides too, and else keeps what it has.
    pub fn gives_text_wrap_to(&self, n: &Node) -> bool {
        counts_for_wrap(n, false) || n.visible && self.holds_only_guides()
    }

    /// `parts`, which leave this object together, each with its text wrap options
    /// ([`Self::text_wrap_to_give`]) when it takes them ([`Self::gives_text_wrap_to`]), else as it is. A
    /// guide beside artwork in `parts` does not take them, also when that was hidden in this object, as the
    /// paths of a Live Paint group are.
    pub fn parts_with_text_wrap(&self, mut parts: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
        if let Some(wrap) = self.text_wrap_to_give(parts.iter().map(Arc::as_ref)) {
            let guides = shows_only_guides(&parts) && self.holds_only_guides();
            for n in parts.iter_mut().filter(|n| counts_for_wrap(n, guides)) {
                Arc::make_mut(n).extras_mut().wrap = Some(wrap);
            }
        }
        parts
    }

    /// Give the objects of `objects`, which take the place of this live object, compound path or compound
    /// shape, its text wrap options ([`Self::text_wrap_to_give`]) when they take them
    /// ([`Self::gives_text_wrap_to`]). They keep their own when it has none to give. The boundary of a
    /// Repeater gets none.
    pub fn give_text_wrap(&self, objects: &mut [Node]) {
        if self.extras().wrap.is_none() {
            return;
        }
        let (boundary, guides) = (self.repeater_boundary(), self.holds_only_guides());
        let takes = |n: &Node| counts_for_wrap(n, guides) && Some(n.id) != boundary;
        if let Some(wrap) = self.text_wrap_to_give(objects.iter().filter(|n| takes(n))) {
            for n in objects.iter_mut().filter(|n| takes(n)) {
                n.extras_mut().wrap = Some(wrap);
            }
        }
    }

    /// The members of this group or compound path, bottom first, each with whether it takes the text
    /// wrap options of the group: type wraps around the clipping path of a clip group, so only that
    /// takes them. In any other group, the guides take them only when it holds nothing else.
    fn members_by_text_wrap(&self) -> impl Iterator<Item = (bool, &Arc<Node>)> {
        let clip = self.clipping_path_index();
        let guides = clip.is_none() && self.holds_only_guides();
        let takes = move |i: usize, c: &Node| clip.map_or_else(|| guides || !c.holds_only_guides(), |clip| clip == i);
        self.children().into_iter().flatten().enumerate().map(move |(i, c)| (takes(i, c), c))
    }

    /// The text wrap options this group or compound path gives its shown members when they take its
    /// place ([`Self::text_wrap_to_give`]). A clip group gives them to its clipping path, and has none to
    /// give when that is hidden.
    pub fn text_wrap_for_members(&self) -> Option<crate::TextWrap> {
        self.extras().wrap?;
        let taking = || self.members_by_text_wrap().filter(|(takes, _)| *takes).map(|(_, n)| &**n);
        self.text_wrap_to_give(taking()).filter(|_| taking().any(|n| n.visible))
    }

    /// The members of this group or compound path as they are when they take its place: the shown ones
    /// have its text wrap options, also in place of their own, so type goes on wrapping around them. A guide
    /// among artwork keeps its own. In a clip group only the clipping path has the options, and the shown art
    /// it clipped has none. The members are as they were when it has none to give
    /// ([`Self::text_wrap_for_members`]). They stay in their stacking order.
    pub fn members_with_text_wrap(&self) -> Vec<Arc<Node>> {
        let Some(wrap) = self.text_wrap_for_members() else { return self.children().cloned().unwrap_or_default() };
        let clips = self.clipping_path_index().is_some();
        let given = |(takes, n): (bool, &Arc<Node>)| {
            if takes {
                return Self::with_text_wrap(n, Some(wrap));
            }
            let mut n = Arc::clone(n);
            if clips && n.shows_text_wrap() {
                Arc::make_mut(&mut n).clear_shown_text_wrap();
            }
            n
        };
        self.members_by_text_wrap().map(given).collect()
    }

    /// Does type find text wrap options in this object: its own, or those of a shown object in a group?
    pub fn shows_text_wrap(&self) -> bool {
        self.visible
            && (self.extras().wrap.is_some()
                || matches!(self.kind, NodeKind::Group { .. }) && self.children().into_iter().flatten().any(|c| c.shows_text_wrap()))
    }

    /// Take the text wrap options that type finds off this object when it is shown: its own and those
    /// of the shown objects in a group, at any depth.
    pub fn clear_shown_text_wrap(&mut self) {
        if !self.visible {
            return;
        }
        if self.extras().wrap.is_some() {
            self.extras_mut().wrap = None;
        }
        if let NodeKind::Group { children, .. } = &mut self.kind {
            for c in children.iter_mut().filter(|c| c.visible) {
                Arc::make_mut(c).clear_shown_text_wrap();
            }
        }
    }

    /// Give this object, the one result of combining `sources`, the text wrap options they share. A
    /// source without options of its own that is a group counts with those its shown members share.
    /// Guides, and objects that hold only guides, keep no text away: they count among the sources only when
    /// this object is one of them too.
    /// Nothing changes when the options differ, when a shown source has none, or when the outline
    /// of this object is over [`crate::text::MAX_TAKEN_WRAP`] and larger than those of the sources
    /// together. Returns whether that limit drops the options.
    #[must_use = "a command warns when the outline limit drops the options"]
    pub fn take_shared_text_wrap(&mut self, sources: &[&Node]) -> bool {
        let guides = self.holds_only_guides();
        let sources: Vec<&Node> = sources.iter().copied().filter(|n| counts_for_wrap(n, guides)).collect();
        let shared = same_text_wrap(sources.iter().map(|n| n.found_text_wrap()));
        if shared.is_none() {
            return false;
        }
        let units = crate::text::wrap_outline_units(self);
        // The sources can be in different layers, so each is measured on its own. Measuring one can
        // take the overlap of its clipping path, so it waits until the size matters.
        let from = || sources.iter().fold(0, |all: usize, n| all.saturating_add(crate::text::wrap_outline_units(n)));
        let fits = units <= crate::text::MAX_TAKEN_WRAP || units <= from();
        if fits {
            self.extras_mut().wrap = shared;
        }
        !fits
    }

    /// The text wrap options of this object, else those that the shown members of a group share. The
    /// clipping path of a clip group does not count, and guides count only in a group that holds nothing
    /// else.
    pub fn found_text_wrap(&self) -> Option<crate::TextWrap> {
        self.extras().wrap.or_else(|| match &self.kind {
            NodeKind::Group { children, .. } => {
                let (clip, guides) = (self.clipping_path_index(), self.holds_only_guides());
                let shown = children.iter().enumerate().filter(|(i, c)| Some(*i) != clip && counts_for_wrap(c, guides));
                same_text_wrap(shown.map(|(_, c)| c.found_text_wrap()))
            }
            _ => None,
        })
    }

    /// Replace the text wrap options that the shown members of this group, which has none itself, share
    /// ([`Self::take_shared_text_wrap`]) by those of `from`, which this group takes the place of. Returns
    /// whether they were replaced: not when `from` has none, when the members share none, or when the
    /// outlines of the objects with the options are together over [`crate::text::MAX_TAKEN_WRAP`] and
    /// larger than that of `from`.
    pub fn replace_shared_text_wrap(&mut self, from: &Node) -> bool {
        self.replace_shared_text_wrap_sized(from, Self::found_wrap_units)
    }

    /// [`Self::replace_shared_text_wrap`] with the size of the outlines of the objects with the options as
    /// `units` gives it, for a group that still changes.
    pub fn replace_shared_text_wrap_sized(&mut self, from: &Node, units: impl FnOnce(&Node) -> usize) -> bool {
        let Some(wrap) = from.extras().wrap else { return false };
        if self.extras().wrap.is_some() || self.found_text_wrap().is_none() {
            return false;
        }
        if !wrap_fits(units(self), crate::text::wrap_outline_units(from)) {
            return false;
        }
        self.set_found_text_wrap(wrap);
        true
    }

    /// The anchors and subpaths of the outlines of the objects whose options [`Self::found_text_wrap`]
    /// finds.
    pub fn found_wrap_units(&self) -> usize {
        let mut found = vec![];
        self.found_wrap_objects(&mut found);
        shown_outline_units(found)
    }

    /// Put the objects whose options [`Self::found_text_wrap`] finds in `found`.
    fn found_wrap_objects<'a>(&'a self, found: &mut Vec<&'a Node>) {
        if self.extras().wrap.is_some() {
            found.push(self);
        } else if let NodeKind::Group { children, .. } = &self.kind {
            let (clip, guides) = (self.clipping_path_index(), self.holds_only_guides());
            for (_, c) in children.iter().enumerate().filter(|(i, c)| Some(*i) != clip && counts_for_wrap(c, guides)) {
                c.found_wrap_objects(found);
            }
        }
    }

    /// Set the options that [`Self::found_text_wrap`] finds to `wrap`.
    fn set_found_text_wrap(&mut self, wrap: crate::TextWrap) {
        let (clip, guides) = (self.clipping_path_index(), self.holds_only_guides());
        if self.extras().wrap.is_some() {
            self.extras_mut().wrap = Some(wrap);
        } else if let NodeKind::Group { children, .. } = &mut self.kind {
            for (_, c) in children.iter_mut().enumerate().filter(|(i, c)| Some(*i) != clip && counts_for_wrap(c, guides)) {
                Arc::make_mut(c).set_found_text_wrap(wrap);
            }
        }
    }

    /// The id of a Repeater's boundary.
    pub fn repeater_boundary(&self) -> Option<NodeId> {
        match &self.kind {
            NodeKind::Repeat(spec) => spec.boundary().map(|b| b.id),
            _ => None,
        }
    }

    /// Does this object or anything in it have text wrap options?
    pub fn holds_text_wrap(&self) -> bool {
        self.extras().wrap.is_some() || self.children().into_iter().flatten().any(|c| c.holds_text_wrap())
    }

    /// Take the text wrap options off this object and everything in it.
    fn clear_text_wrap(&mut self) {
        if self.extras().wrap.is_some() {
            self.extras_mut().wrap = None;
        }
        for c in self.children_mut().into_iter().flatten() {
            Arc::make_mut(c).clear_text_wrap();
        }
    }

    /// The live shape of a path object, if it is one.
    pub fn live_shape(&self) -> Option<&LiveShape> {
        match &self.kind {
            NodeKind::Path { live, .. } => live.as_deref(),
            _ => None,
        }
    }

    /// The live shape of a path object, if it is one, to change.
    pub fn live_shape_mut(&mut self) -> Option<&mut LiveShape> {
        match &mut self.kind {
            NodeKind::Path { live, .. } => live.as_deref_mut(),
            _ => None,
        }
    }

    /// This node with opacity mask `mask` (or none).
    pub fn with_mask(mut self, mask: Option<Box<OpacityMask>>) -> Self {
        self.extras_mut().mask = mask;
        self
    }

    /// What symbol instance `self` multiplies the stroke weights and dash lengths of its symbol's
    /// art by ([`NodeExtras::art_stroke_scale`]): 1 for an instance without one and for every
    /// other object.
    pub fn art_stroke_scale(&self) -> f64 {
        match self.kind {
            NodeKind::SymbolInstance { .. } => self.extras().art_stroke_scale.unwrap_or(1.0),
            _ => 1.0,
        }
    }

    /// Multiply [`Self::art_stroke_scale`] by `k`. A product that is 1 again (within 1e-9) clears
    /// it. Objects other than symbol instances, and a `k` or a product that is not finite and
    /// positive, leave it as it is.
    pub fn scale_art_strokes(&mut self, k: f64) {
        if !matches!(self.kind, NodeKind::SymbolInstance { .. }) {
            return;
        }
        let scale = self.art_stroke_scale() * k;
        if !scale.is_finite() || scale <= 0.0 {
            return;
        }
        self.extras_mut().art_stroke_scale = ((scale - 1.0).abs() > 1e-9).then_some(scale);
    }

    /// The extras, if this node has them allocated (for [`crate::mem`]'s estimate).
    pub(crate) fn extras_box(&self) -> Option<&NodeExtras> {
        self.extras.0.as_deref()
    }
}

/// The text wrap options that all of `wraps` are, when there is one and none is missing.
fn same_text_wrap(mut wraps: impl Iterator<Item = Option<crate::TextWrap>>) -> Option<crate::TextWrap> {
    let first = wraps.next().flatten()?;
    wraps.all(|w| w == Some(first)).then_some(first)
}

/// Whether `n` counts for the text wrap options that objects share: it is shown, and it can keep text away,
/// as a guide or an object that holds only guides cannot. Those count too with `guides`.
fn counts_for_wrap(n: &Node, guides: bool) -> bool {
    n.visible && (guides || !n.holds_only_guides())
}

/// Whether the shown objects of `objects` are all guides or hold only guides.
fn shows_only_guides(objects: &[Arc<Node>]) -> bool {
    objects.iter().filter(|n| n.visible).all(|n| n.holds_only_guides())
}

/// The text wrap options that every shown object of `objects` that counts ([`counts_for_wrap`]) has
/// itself, when there is one.
fn shared_text_wrap(objects: &[Arc<Node>], guides: bool) -> Option<crate::TextWrap> {
    same_text_wrap(objects.iter().filter(|n| counts_for_wrap(n, guides)).map(|n| n.extras().wrap))
}

/// The anchors and subpaths of the outlines type would wrap around with each shown object of
/// `objects` a wrap object ([`crate::text::wrap_outline_units`]).
fn shown_outline_units<'a>(objects: impl IntoIterator<Item = &'a Node>) -> usize {
    crate::text::outline_units_together(objects.into_iter().filter(|n| n.visible))
}

/// May an outline of `units` take the text wrap of one of `from`: it is within
/// [`crate::text::MAX_TAKEN_WRAP`], or no larger than that one.
fn wrap_fits(units: usize, from: usize) -> bool {
    units <= crate::text::MAX_TAKEN_WRAP || units <= from
}

/// [`Node::extras_mut`]: the node's extras while they change. It holds no [`NodeExtras`] itself: they take
/// about 1 KB, which each function that changes them would keep on the stack, also one that calls itself for
/// each level of objects.
pub struct ExtrasMut<'a> {
    slot: &'a mut Option<Box<NodeExtras>>,
}

impl std::ops::Deref for ExtrasMut<'_> {
    type Target = NodeExtras;
    fn deref(&self) -> &NodeExtras {
        self.slot.as_deref().unwrap_or(&NO_EXTRAS)
    }
}

impl std::ops::DerefMut for ExtrasMut<'_> {
    fn deref_mut(&mut self) -> &mut NodeExtras {
        self.slot.get_or_insert_with(unset_extras)
    }
}

impl Drop for ExtrasMut<'_> {
    fn drop(&mut self) {
        if self.slot.as_deref().is_some_and(|e| *e == NO_EXTRAS) {
            *self.slot = None;
        }
    }
}

/// Extras that are all unset. Not inlined, so that the caller keeps no room for them on the stack.
#[inline(never)]
fn unset_extras() -> Box<NodeExtras> {
    Box::default()
}
