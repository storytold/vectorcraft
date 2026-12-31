use super::attributes::ObjectAttributes;
use super::extras::{ClipPaintBounds, Extras, NO_EXTRAS, NodeExtras};
use super::ids::NodeId;
use super::kind::NodeKind;
use super::opacity::{Knockout, OpacityMask};
use super::{Appearance, BlendMode, Deserialize, Node, PathData, Serialize, one, yes};
use crate::source::{Chunks, need_memory};

/// Field `name` of a [`Node`] written as `v`, or skipped. A function of its own, so the long field
/// list stays one straight run of calls.
fn write_field<S: serde::ser::SerializeStruct, T: Serialize + ?Sized>(st: &mut S, skip: bool, name: &'static str, v: &T) -> Result<(), S::Error> {
    if skip { st.skip_field(name) } else { st.serialize_field(name, v) }
}

impl Node {
    /// The node that `v` holds. Outside this crate, use this instead of `serde_json::from_value`,
    /// which compiles the reader of every object kind again in each crate that calls it.
    #[inline(never)]
    pub fn from_value(v: serde_json::Value) -> Result<Node, serde_json::Error> {
        serde_json::from_value(v)
    }
}

/// How a [`Node`] is written: the flat field list of the file format, in its order, borrowed from
/// the node and its extras (nothing is copied). The node reads back through `NodeWire`.
impl Serialize for Node {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use crate::skip::{is_default, is_one, is_true};
        use serde::ser::SerializeStruct;
        let e = self.extras();
        let generated = crate::generated::written(e.generated.as_deref());
        // As the derive did: the fields written, then each field written or skipped in order.
        let skips = [
            false,
            self.name.is_none(),
            is_true(&self.visible),
            is_default(&self.locked),
            is_one(&self.opacity),
            is_default(&self.blend),
            is_default(&self.isolate),
            is_default(&self.knockout),
            is_default(&self.knockout_shape),
            is_default(&self.appearance),
            e.mask.is_none(),
            e.trace.is_none(),
            e.wrap.is_none(),
            e.auto_layer_name.is_none(),
            e.graph.is_none(),
            e.series_index.is_none(),
            is_default(&e.graph_axes),
            is_default(&e.graph_design_art),
            e.filled_line.is_none(),
            is_default(&e.type_outlines),
            is_default(&e.pixelated),
            e.shaper.is_none(),
            false,
            e.graphic_style.is_none(),
            e.attrs.is_none(),
            e.slice.is_none(),
            is_default(&self.bbox_angle),
            e.perspective.is_none(),
            e.dimension.is_none(),
            e.mockup.is_none(),
            e.connector.is_none(),
            e.connector_waypoints.is_empty(),
            e.connector_label.is_none(),
            e.port_frame.is_none(),
            e.port_segment_delta.is_none(),
            e.flare.is_none(),
            e.intertwine.is_none(),
            e.intertwine_tiers.is_empty(),
            e.live_paint_gaps.is_none(),
            e.objects_on_path.is_none(),
            e.colorize.is_none(),
            is_default(&e.colorize_overprint),
            is_default(&e.colorize_opaque),
            is_default(&e.colorize_clear_on_screen),
            is_default(&e.compound_shape),
            is_default(&e.shape_mode),
            e.symbol_overrides.is_empty(),
            e.art_stroke_scale.is_none(),
            e.repeater_color.is_none(),
            e.envelope_edit_margin.is_none(),
            is_default(&e.pixel_aligned),
            e.color_mask.is_none(),
            is_default(&e.warp_piece),
            e.warp_outline.is_none(),
            is_default(&e.clip_pieces),
            is_default(&e.clip_intersect),
            is_default(&e.clip_wrapper),
            e.clip_paint_bounds.is_none(),
            e.image_quad.is_none(),
            is_default(&e.embedded_profile),
            is_default(&e.raised_copy),
            is_default(&e.instance_art),
            is_default(&e.copies_together),
            e.placed_around.is_none() || !matches!(self.kind, NodeKind::PlacedDocument(_)),
            generated.is_none(),
        ];
        let mut st = s.serialize_struct("Node", skips.iter().filter(|s| !**s).count())?;
        let mut skip = skips.into_iter();
        macro_rules! field {
            ($name:literal, $v:expr) => {
                write_field(&mut st, skip.next().unwrap_or(false), $name, $v)?;
            };
        }
        field!("id", &self.id);
        field!("name", &self.name);
        field!("visible", &self.visible);
        field!("locked", &self.locked);
        field!("opacity", &self.opacity);
        field!("blend", &self.blend);
        field!("isolate", &self.isolate);
        field!("knockout", &self.knockout);
        field!("knockout_shape", &self.knockout_shape);
        field!("appearance", &self.appearance);
        field!("mask", &e.mask);
        field!("trace", &e.trace);
        field!("wrap", &e.wrap);
        field!("auto_layer_name", &e.auto_layer_name);
        field!("graph", &e.graph);
        field!("series_index", &e.series_index);
        field!("graph_axes", &e.graph_axes);
        field!("graph_design_art", &e.graph_design_art);
        field!("filled_line", &e.filled_line);
        field!("type_outlines", &e.type_outlines);
        field!("pixelated", &e.pixelated);
        field!("shaper", &e.shaper);
        // A generated art object's art, written while this lives, holds plain art only.
        let _inside = generated.map(|_| crate::generated::Inside::enter());
        let kind = if e.clipping && matches!(self.kind, NodeKind::Path { clipping: false, .. }) {
            let mut kind = self.kind.clone();
            if let NodeKind::Path { clipping, .. } = &mut kind {
                *clipping = true;
            }
            std::borrow::Cow::Owned(kind)
        } else {
            std::borrow::Cow::Borrowed(&self.kind)
        };
        field!("kind", kind.as_ref());
        field!("graphic_style", &e.graphic_style);
        field!("attrs", &e.attrs);
        field!("slice", &e.slice);
        field!("bbox_angle", &self.bbox_angle);
        field!("perspective", &e.perspective);
        field!("dimension", &e.dimension);
        field!("mockup", &e.mockup);
        field!("connector", &e.connector);
        field!("connector_waypoints", &e.connector_waypoints);
        field!("connector_label", &e.connector_label);
        field!("port_frame", &e.port_frame);
        field!("port_segment_delta", &e.port_segment_delta);
        field!("flare", &e.flare);
        field!("intertwine", &e.intertwine);
        field!("intertwine_tiers", &e.intertwine_tiers);
        field!("live_paint_gaps", &e.live_paint_gaps);
        field!("objects_on_path", &e.objects_on_path);
        field!("colorize", &e.colorize);
        field!("colorize_overprint", &e.colorize_overprint);
        field!("colorize_opaque", &e.colorize_opaque);
        field!("colorize_clear_on_screen", &e.colorize_clear_on_screen);
        field!("compound_shape", &e.compound_shape);
        field!("shape_mode", &e.shape_mode);
        field!("symbol_overrides", &e.symbol_overrides);
        field!("art_stroke_scale", &e.art_stroke_scale);
        field!("repeater_color", &e.repeater_color);
        field!("envelope_edit_margin", &e.envelope_edit_margin);
        field!("pixel_aligned", &e.pixel_aligned);
        field!("color_mask", &e.color_mask);
        field!("warp_piece", &e.warp_piece);
        field!("warp_outline", &e.warp_outline);
        field!("clip_pieces", &e.clip_pieces);
        field!("clip_intersect", &e.clip_intersect);
        field!("clip_wrapper", &e.clip_wrapper);
        field!("clip_paint_bounds", &e.clip_paint_bounds);
        field!("image_quad", &e.image_quad);
        field!("embedded_profile", &e.embedded_profile);
        field!("raised_copy", &e.raised_copy);
        field!("instance_art", &e.instance_art);
        field!("copies_together", &e.copies_together);
        field!("placed_around", &e.placed_around);
        field!("generated", &generated.map(|g| crate::generated::Wire::of(g, self)));
        st.end()
    }
}

/// Most objects one chunk of a document may hold when it is read ([`with_node_budget_in_chunks`]):
/// 4M (about 1 GB of the smallest objects), 512K in the web build. Paths have their own anchor budget
/// ([`craft_geom::path::MAX_READ_ANCHORS`]); this one bounds the objects themselves.
pub const MAX_READ_NODES: usize = if cfg!(target_arch = "wasm32") { 512 << 10 } else { 4 << 20 };

/// The most objects and path anchors a document may have to be saved as a native file. The web app
/// reads every file as one chunk, so it has the limits of one: [`MAX_READ_NODES`] and
/// [`craft_geom::path::MAX_READ_ANCHORS`]. On the desktop they are `None`: a longer file may hold more,
/// and what a save writes takes enough bytes to stay within the limits for its length ([`Chunks`]).
pub const SAVE_LIMITS: Option<(usize, usize)> =
    if cfg!(target_family = "wasm") { Some((MAX_READ_NODES, craft_geom::path::MAX_READ_ANCHORS)) } else { None };

/// How many times the free memory is checked while as many objects as one chunk may hold are read, past
/// the first chunk's.
const MEMORY_CHECKS: usize = 8;
/// About the memory an object takes with its paths, in bytes.
const NODE_MEMORY: u64 = 1 << 10;

/// The objects a read may still hold.
#[derive(Clone, Copy)]
struct NodeBudget {
    left: usize,
    /// The most objects of all the chunks.
    max: usize,
    /// The objects that are read before the free memory is checked: those of one chunk.
    chunk: usize,
}

impl NodeBudget {
    fn new(max: usize, chunk: usize) -> Self {
        Self { left: max, max, chunk }
    }

    /// Takes one object. Past the first chunk's objects, the free memory has to have room for the next.
    fn take<E: serde::de::Error>(mut self) -> Result<Self, E> {
        self.left = self.left.checked_sub(1).ok_or_else(|| E::custom(format!("the document has more than {} objects", self.max)))?;
        let past = (self.max - self.left).saturating_sub(self.chunk);
        let step = (self.chunk / MEMORY_CHECKS).max(1);
        if past > 0 && (past - 1).is_multiple_of(step) {
            need_memory(NODE_MEMORY.saturating_mul(step as u64)).map_err(E::custom)?;
        }
        Ok(self)
    }
}

std::thread_local! {
    /// The budget of the document being read on this thread ([`with_node_budget`]).
    static NODES_LEFT: std::cell::Cell<Option<NodeBudget>> = const { std::cell::Cell::new(None) };
}

/// Run `f` (which reads nodes with serde) letting it read at most `max` objects together; reading
/// more fails. A compressed file of repeated empty objects stays small while they take gigabytes
/// once read, about 270 bytes each against some 50 in the file (#3587).
pub fn with_node_budget<T>(max: usize, f: impl FnOnce() -> T) -> T {
    with_node_budget_in_chunks(max, Chunks::default(), f)
}

/// [`with_node_budget`] for a document read in `chunks` of at most `max` objects each. Reading more
/// objects than one chunk may hold also fails, with [`SourceError::Memory`]'s text, when the free memory
/// has no room for them ([`need_memory`]).
///
/// [`SourceError::Memory`]: crate::source::SourceError::Memory
pub fn with_node_budget_in_chunks<T>(max: usize, chunks: Chunks, f: impl FnOnce() -> T) -> T {
    within(NodeBudget::new(chunks.count(max), max), f)
}

/// Run `f` with `budget`, and put the budget around it back.
fn within<T>(budget: NodeBudget, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<NodeBudget>);
    impl Drop for Restore {
        fn drop(&mut self) {
            NODES_LEFT.set(self.0);
        }
    }
    let _restore = Restore(NODES_LEFT.replace(Some(budget)));
    f()
}

/// Give retained object metadata its own budget, with the same limit as the object list.
pub(crate) fn with_separate_node_budget<T>(read: impl FnOnce() -> T) -> T {
    let budget = NODES_LEFT.get().map_or(NodeBudget::new(MAX_READ_NODES, MAX_READ_NODES), |b| NodeBudget::new(b.max, b.chunk));
    within(budget, read)
}

/// A node's id, counting the node against [`with_node_budget`]. Every node has exactly one id, so
/// each counts once, and the id usually comes first, before the node's children are read.
fn counted_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<NodeId, D::Error> {
    let id = NodeId::deserialize(d)?;
    count_one()?;
    Ok(id)
}

/// Count one object against [`with_node_budget`].
fn count_one<E: serde::de::Error>() -> Result<(), E> {
    if let Some(budget) = NODES_LEFT.get() {
        NODES_LEFT.set(Some(budget.take()?));
    }
    Ok(())
}

/// A list read from a file (a member's Intertwine areas of tier 2 and up, an instance's symbol
/// overrides, a document's saved ruler guides), each item counting against [`with_node_budget`]
/// as an object does: a compressed file of repeated empty items stays small while they take
/// memory once read.
pub(crate) fn counted_list<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    struct Items<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Items<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut out = Vec::new();
            while let Some(item) = seq.next_element::<T>()? {
                count_one()?;
                out.push(item);
            }
            Ok(out)
        }
    }
    d.deserialize_seq(Items(std::marker::PhantomData))
}

/// How a [`Node`] is read: the flat field list of the file format. Fields move into the node
/// (and its extras, allocated only when one is set) without a copy of what they own.
#[derive(Deserialize)]
#[serde(rename = "Node")]
pub(super) struct NodeWire {
    #[serde(deserialize_with = "counted_id")]
    id: NodeId,
    #[serde(default)]
    name: Option<String>,
    #[serde(default = "yes")]
    visible: bool,
    #[serde(default)]
    locked: bool,
    #[serde(default = "one")]
    opacity: f32,
    #[serde(default)]
    blend: BlendMode,
    #[serde(default)]
    isolate: bool,
    #[serde(default)]
    knockout: Knockout,
    #[serde(default)]
    knockout_shape: bool,
    #[serde(default)]
    appearance: crate::Shared<Appearance>,
    #[serde(default)]
    mask: Option<Box<OpacityMask>>,
    #[serde(default)]
    trace: Option<Box<serde_json::Value>>,
    #[serde(default)]
    wrap: Option<crate::text::TextWrap>,
    #[serde(default)]
    graph: Option<Box<crate::graph::GraphSpec>>,
    #[serde(default)]
    #[serde(alias = "eps_page_layer")]
    auto_layer_name: Option<u64>,
    #[serde(default)]
    series_index: Option<u32>,
    #[serde(default)]
    graph_axes: bool,
    #[serde(default)]
    graph_design_art: bool,
    #[serde(default)]
    filled_line: Option<bool>,
    #[serde(default)]
    type_outlines: bool,
    #[serde(default)]
    pixelated: bool,
    #[serde(default)]
    shaper: Option<Box<crate::shaper::ShaperSpec>>,
    kind: NodeKind,
    #[serde(default)]
    graphic_style: Option<u32>,
    #[serde(default)]
    attrs: Option<Box<ObjectAttributes>>,
    #[serde(default)]
    slice: Option<Box<crate::SliceOptions>>,
    #[serde(default)]
    bbox_angle: f64,
    #[serde(default)]
    perspective: Option<Box<crate::PerspectiveAttachment>>,
    #[serde(default)]
    dimension: Option<Box<crate::dimension::Dimension>>,
    #[serde(default, deserialize_with = "crate::mockup::from_file")]
    mockup: Option<Box<crate::mockup::MockupSpec>>,
    #[serde(default)]
    connector: Option<crate::connector::Connector>,
    #[serde(default)]
    connector_waypoints: Vec<craft_geom::Point>,
    #[serde(default)]
    connector_label: Option<crate::connector::Label>,
    #[serde(default)]
    port_frame: Option<craft_geom::Affine>,
    #[serde(default)]
    port_segment_delta: Option<craft_geom::Vec2>,
    #[serde(default)]
    flare: Option<Box<crate::flare::FlareSpec>>,
    #[serde(default)]
    intertwine: Option<Box<PathData>>,
    #[serde(default, deserialize_with = "counted_list")]
    intertwine_tiers: Vec<PathData>,
    #[serde(default)]
    live_paint_gaps: Option<Box<crate::live_paint::GapOptions>>,
    #[serde(default)]
    objects_on_path: Option<Box<crate::objects_on_path::ObjectsOnPath>>,
    #[serde(default)]
    colorize: Option<Box<vectorcraft_color::Paint>>,
    #[serde(default)]
    colorize_overprint: bool,
    #[serde(default)]
    colorize_opaque: bool,
    #[serde(default)]
    colorize_clear_on_screen: bool,
    #[serde(default)]
    compound_shape: bool,
    #[serde(default)]
    shape_mode: crate::ShapeMode,
    #[serde(default, deserialize_with = "counted_list")]
    symbol_overrides: Vec<crate::SymbolOverride>,
    #[serde(default)]
    art_stroke_scale: Option<f64>,
    #[serde(default)]
    repeater_color: Option<Box<vectorcraft_color::Paint>>,
    #[serde(default)]
    envelope_edit_margin: Option<[f32; 4]>,
    #[serde(default)]
    pixel_aligned: bool,
    #[serde(default)]
    color_mask: Option<Box<crate::color_mask::ColorMask>>,
    #[serde(default)]
    warp_piece: bool,
    #[serde(default)]
    warp_outline: Option<[[f32; 2]; 3]>,
    #[serde(default)]
    clip_pieces: bool,
    #[serde(default)]
    clip_intersect: bool,
    #[serde(default)]
    clip_wrapper: bool,
    #[serde(default)]
    clip_paint_bounds: Option<Box<ClipPaintBounds>>,
    #[serde(default, deserialize_with = "image_corners")]
    image_quad: Option<SavedCorners>,
    /// Kept for images only.
    #[serde(default)]
    embedded_profile: bool,
    /// Kept for clip groups only.
    #[serde(default)]
    raised_copy: bool,
    /// Kept for groups only.
    #[serde(default)]
    instance_art: bool,
    #[serde(default)]
    copies_together: bool,
    /// Kept for placed documents only.
    #[serde(default)]
    placed_around: Option<Box<[craft_geom::Affine; 3]>>,
    /// Read as it is and checked against the node's kind and art ([`crate::generated`]).
    #[serde(default, deserialize_with = "present_value")]
    generated: Option<serde_json::Value>,
}

/// A field's value as a file holds it, a null included: only an absent field is none.
fn present_value<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(d).map(Some)
}

/// A value saved as an image's corners that is not four points.
struct NoCorners;

/// The corners that a file holds for an image.
type SavedCorners = Result<Box<[craft_geom::Point; 4]>, NoCorners>;

/// The distortion of image `im` from the corners a file holds. `None` without any, and for corners the
/// image cannot take, so that a later transform cannot make them its own: the image is then placed by
/// its transform, and [`crate::lost::counting`] counts it.
fn usable_corners(im: &super::ImageObject, saved: Option<SavedCorners>) -> Option<Box<[craft_geom::Point; 4]>> {
    match saved? {
        Ok(q) if crate::image_quad::check_for(im, &q).is_ok() => Some(q),
        _ => {
            crate::lost::count(|lost| lost.distortions += 1);
            None
        }
    }
}

/// A distorted image's corners as a file holds them: a list of exactly four points, else
/// [`NoCorners`]. A null is none. A point is `[x, y]` or `{"x": x, "y": y}`. A value that is not a
/// list, or a list with an entry that is not a point, is [`NoCorners`] too. Values that are not
/// taken are skipped as they are read, without being kept in memory, and at most four entries of a
/// longer list are decoded.
fn image_corners<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<SavedCorners>, D::Error> {
    use craft_geom::Point;
    use serde::de::{Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
    use std::fmt::{Formatter, Result as FmtResult};

    /// Skips the rest of a list; true when it held another entry.
    fn rest_of_list<'de, A: SeqAccess<'de>>(mut seq: A) -> Result<bool, A::Error> {
        let mut more = false;
        while seq.next_element::<IgnoredAny>()?.is_some() {
            more = true;
        }
        Ok(more)
    }
    fn rest_of_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<(), A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(())
    }
    // The visitors below give none for a value of a kind they do not take.
    macro_rules! none_for {
        (scalars) => {
            fn visit_bool<E: Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_str<E: Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
        };
        (numbers) => {
            fn visit_i64<E: Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_u64<E: Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_f64<E: Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(None)
            }
        };
        (maps $de:lifetime) => {
            fn visit_map<A: MapAccess<$de>>(self, map: A) -> Result<Self::Value, A::Error> {
                rest_of_map(map)?;
                Ok(None)
            }
        };
    }

    /// A coordinate: a number, else none.
    struct Coord(Option<f64>);
    impl<'de> serde::Deserialize<'de> for Coord {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = Option<f64>;
                fn expecting(&self, f: &mut Formatter) -> FmtResult {
                    f.write_str("a number")
                }
                fn visit_i64<E: Error>(self, v: i64) -> Result<Self::Value, E> {
                    Ok(Some(v as f64))
                }
                fn visit_u64<E: Error>(self, v: u64) -> Result<Self::Value, E> {
                    Ok(Some(v as f64))
                }
                fn visit_f64<E: Error>(self, v: f64) -> Result<Self::Value, E> {
                    Ok(Some(v))
                }
                fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
                    rest_of_list(seq)?;
                    Ok(None)
                }
                none_for!(scalars);
                none_for!(maps 'de);
            }
            d.deserialize_any(V).map(Coord)
        }
    }

    /// The name of a point's field.
    enum Key {
        X,
        Y,
        Other,
    }
    impl<'de> serde::Deserialize<'de> for Key {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl Visitor<'_> for V {
                type Value = Key;
                fn expecting(&self, f: &mut Formatter) -> FmtResult {
                    f.write_str("a field name")
                }
                fn visit_str<E: Error>(self, v: &str) -> Result<Key, E> {
                    Ok(match v {
                        "x" => Key::X,
                        "y" => Key::Y,
                        _ => Key::Other,
                    })
                }
            }
            d.deserialize_identifier(V)
        }
    }

    /// One entry of the list: a point, else none.
    struct Corner(Option<Point>);
    impl<'de> serde::Deserialize<'de> for Corner {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = Option<Point>;
                fn expecting(&self, f: &mut Formatter) -> FmtResult {
                    f.write_str("a point")
                }
                fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                    let x = seq.next_element::<Coord>()?.and_then(|c| c.0);
                    let y = match x {
                        Some(_) => seq.next_element::<Coord>()?.and_then(|c| c.0),
                        None => None,
                    };
                    let more = rest_of_list(seq)?;
                    Ok(x.zip(y).filter(|_| !more).map(|(x, y)| Point::new(x, y)))
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                    let (mut x, mut y, mut bad) = (None, None, false);
                    while let Some(key) = map.next_key::<Key>()? {
                        let slot = match key {
                            Key::X => &mut x,
                            Key::Y => &mut y,
                            Key::Other => {
                                map.next_value::<IgnoredAny>()?;
                                continue;
                            }
                        };
                        let v = map.next_value::<Coord>()?.0;
                        // A repeated or non-numeric coordinate makes the entry no point.
                        bad |= slot.is_some() || v.is_none();
                        *slot = slot.or(v);
                    }
                    Ok(x.zip(y).filter(|_| !bad).map(|(x, y)| Point::new(x, y)))
                }
                none_for!(scalars);
                none_for!(numbers);
            }
            d.deserialize_any(V).map(Corner)
        }
    }

    struct Corners;
    impl<'de> Visitor<'de> for Corners {
        type Value = Option<Box<[Point; 4]>>;
        fn expecting(&self, f: &mut Formatter) -> FmtResult {
            f.write_str("a list of points")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut points = Vec::with_capacity(4);
            let mut malformed = false;
            while points.len() < 4 && !malformed {
                match seq.next_element::<Corner>()? {
                    Some(Corner(Some(p))) => points.push(p),
                    Some(Corner(None)) => malformed = true,
                    None => break,
                }
            }
            // A malformed or fifth entry drops the field, so the rest is skipped without decoding it.
            let extra = rest_of_list(seq)?;
            Ok(match <[Point; 4]>::try_from(points) {
                Ok(q) if !extra && !malformed => Some(Box::new(q)),
                _ => None,
            })
        }
        none_for!(scalars);
        none_for!(numbers);
        none_for!(maps 'de);
    }

    /// The field: a null, or the corners.
    struct Field;
    impl<'de> Visitor<'de> for Field {
        type Value = Option<SavedCorners>;
        fn expecting(&self, f: &mut Formatter) -> FmtResult {
            f.write_str("a list of points")
        }
        fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_any(Corners).map(|corners| Some(corners.ok_or(NoCorners)))
        }
    }
    d.deserialize_option(Field)
}

impl From<NodeWire> for Node {
    fn from(mut w: NodeWire) -> Self {
        let image_quad = match &w.kind {
            NodeKind::Image(im) => usable_corners(im, w.image_quad),
            _ => None,
        };
        let extras = NodeExtras {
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
            copies_together: w.copies_together,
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
            mask: w.mask,
            compact_unlinked_mask: false,
            blend_box: None,
            placed_image: None,
            trace: w.trace,
            wrap: w.wrap,
            auto_layer_name: w.auto_layer_name,
            graph: w.graph,
            series_index: w.series_index,
            graph_axes: w.graph_axes,
            graph_design_art: w.graph_design_art,
            filled_line: w.filled_line,
            type_outlines: w.type_outlines,
            type_rows_below: 0..0,
            inline_art: false,
            operand_instance: false,
            measured_piece: false,
            unpainted_letters: false,
            outlined_text_stroke: false,
            clip_type_paint: false,
            shape_source: None,
            paint_row_of: None,
            open_outline: false,
            woven: vec![],
            hidden_text_strokes: false,
            hidden_text_paints: vec![],
            converted_type: false,
            repeater_copies: false,
            symbol_art: false,
            object_pieces: false,
            bent_type: None,
            pattern_tiles: false,
            mesh_one_color: [false; 3],
            instance_art: w.instance_art,
            placed_around: w.placed_around,
            laid_out_in: None,
            slicing_box: None,
            laid_out_as: None,
            gradient_box: None,
            gradient_art: None,
            pixelated: w.pixelated,
            shaper: w.shaper,
            graphic_style: w.graphic_style,
            attrs: w.attrs,
            slice: w.slice,
            perspective: w.perspective,
            dimension: w.dimension,
            mockup: w.mockup,
            connector: w.connector,
            connector_waypoints: crate::connector::usable_waypoints(w.connector_waypoints),
            connector_label: w.connector_label.and_then(crate::connector::Label::usable),
            port_frame: w.port_frame,
            port_segment_delta: w.port_segment_delta,
            flare: w.flare,
            intertwine: w.intertwine,
            intertwine_tiers: w.intertwine_tiers,
            live_paint_gaps: w.live_paint_gaps,
            objects_on_path: w.objects_on_path,
            colorize: w.colorize,
            colorize_overprint: w.colorize_overprint,
            colorize_opaque: w.colorize_opaque,
            colorize_clear_on_screen: w.colorize_clear_on_screen,
            compound_shape: w.compound_shape,
            shape_mode: w.shape_mode,
            symbol_overrides: w.symbol_overrides,
            // A scale that is not finite and positive, or that is 1, scales nothing.
            art_stroke_scale: w.art_stroke_scale.filter(|k| k.is_finite() && *k > 0.0 && (k - 1.0).abs() > 1e-9),
            repeater_color: w.repeater_color,
            plate_override_strokes: None,
            plate_override_fills: None,
            plate_stain: None,
            plate_repeater_color: None,
            mounted_stroke_path: None,
            mounted_source_xf: None,
            mounted_live_source: None,
            envelope_edit_margin: w.envelope_edit_margin.filter(|m| !m.iter().any(|v| !v.is_finite())),
            pixel_aligned: w.pixel_aligned,
            color_mask: w.color_mask,
            warp_piece: w.warp_piece,
            warp_outline: w.warp_outline.filter(|t| !t.as_flattened().iter().any(|v| !v.is_finite())),
            clip_pieces: w.clip_pieces,
            // Marks another kind of node holds are cleared below ([`Node::drop_marks_of_other_kinds`]).
            clip_intersect: w.clip_intersect,
            clip_wrapper: w.clip_wrapper,
            clip_paint_bounds: w.clip_paint_bounds,
            image_quad,
            embedded_profile: w.embedded_profile,
            raised_copy: w.raised_copy,
            generated: w.generated.and_then(|g| crate::generated::read(g, &mut w.kind)),
            // Non-path clipping marks are restored by the containing mask on read.
            clipping: false,
        };
        if let NodeKind::Group { clip: true, children } | NodeKind::Layer { clip: true, children, .. } = &mut w.kind
            // test-lint: allow clip-by-place a file keeps the clipping path first, and this sets its mark
            && let Some(mask) = children.first_mut()
            && !matches!(mask.kind, NodeKind::Path { .. } | NodeKind::RulerGuide { .. })
        {
            std::sync::Arc::make_mut(mask).set_clipping_path(true);
        }
        let mut node = Node {
            id: w.id,
            name: w.name,
            visible: w.visible,
            locked: w.locked,
            opacity: w.opacity,
            blend: w.blend,
            isolate: w.isolate,
            knockout: w.knockout,
            knockout_shape: w.knockout_shape,
            appearance: w.appearance,
            kind: w.kind,
            bbox_angle: w.bbox_angle,
            extras: Extras((extras != NO_EXTRAS).then(|| Box::new(extras))),
        };
        node.drop_marks_of_other_kinds();
        crate::mockup::drop_unusable(&mut node);
        node
    }
}
