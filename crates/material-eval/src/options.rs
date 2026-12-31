use craft_texture::Image;
use materialcraft_core::{NodeId, OutputFormat, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// What to cook and how
#[derive(Clone)]
pub struct Options<'a> {
    /// One-texel stand-in for a generator already evaluated by the enclosing instance.
    pub(crate) probe_source: Option<(NodeId, std::sync::Arc<crate::NodeResult>)>,
    pub environment: materialcraft_core::EvaluationEnvironment,
    pub parent_tiling: Option<[bool; 2]>,
    pub parent_pixel_ratio: Option<i32>,
    pub parent_base: Option<crate::ResolvedBaseParameters>,
    /// Cap on the larger side of each output. `None` cooks at full size.
    pub max_size: Option<u32>,
    /// Cook only these nodes and what they depend on (`None` = the whole graph). The result then holds these nodes and
    /// the small images that led to them.
    pub only: Option<Vec<NodeId>>,
    /// Images for the graph's input nodes, by identifier (graph instances)
    pub inputs: BTreeMap<String, Image>,
    /// Upstream storage precision for caller-supplied images. Unspecified floating inputs use full precision.
    pub input_formats: BTreeMap<String, OutputFormat>,
    /// Resolved source properties for each image wired to a graph instance.
    pub input_bases: BTreeMap<String, crate::ResolvedBaseParameters>,
    /// Caller textures which have only their base level when passed through an instance.
    pub base_level_inputs: BTreeSet<String>,
    /// Original storage of decoded external files. Wired graph inputs use their upstream format.
    pub bitmap_formats: BTreeMap<String, OutputFormat>,
    /// Values for the graph's exposed parameters (graph instances), over the graph's own
    pub overrides: BTreeMap<String, Value>,
    /// Exposed inputs whose fixed instance arguments can be folded during function evaluation.
    pub literal_inputs: Vec<String>,
    /// Decodes a package resource (bitmap) by name
    pub resource: &'a crate::ResourceDecoder<'a>,
    /// Set from another thread to stop the cook. It is read between nodes, and during the nodes that run a function
    /// for each pixel or draw a pattern.
    pub cancel: Option<&'a AtomicBool>,
    /// Pixels that nodes can still draw, in this graph and every graph it uses. A node that needs more fails. An image
    /// taken from the cache does not count.
    pub pixels: Option<&'a AtomicU64>,
    /// Set when a drawing exceeds the pixel allowance.
    pub pixel_limit_hit: Option<&'a AtomicBool>,
    pub depth: u32,
    /// Root package supplies the shared registry when evaluating an external graph
    pub registry: Option<&'a materialcraft_core::Package>,
    pub resource_root: Option<&'a crate::ResourceDecoder<'a>>,
    pub(crate) resource_package: Option<&'a str>,
}

impl<'a> Options<'a> {
    pub(crate) fn decode_resource(&self, key: &str) -> Option<Image> {
        if let Some(package) = self.resource_package {
            let (name, space) = materialcraft_nodes::BitmapColorSpace::split_resource_key(key);
            (self.resource)(&space.resource_key(&format!("{package}\0{name}")))
        } else {
            (self.resource)(key)
        }
    }

    pub(crate) fn canceled(&self) -> bool {
        self.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    /// Take the pixels of one drawn image from those that are left.
    pub(crate) fn charge(&self, w: u32, h: u32) -> Result<(), String> {
        let Some(left) = self.pixels else { return Ok(()) };
        let need = u64::from(w) * u64::from(h);
        let charged = left.try_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(need));
        charged.map(|_| ()).map_err(|_| {
            if let Some(hit) = self.pixel_limit_hit {
                hit.store(true, Ordering::Relaxed);
            }
            crate::TOO_MANY_PIXELS.into()
        })
    }

    pub fn new(resource: &'a crate::ResourceDecoder<'a>) -> Options<'a> {
        Options {
            probe_source: None,
            environment: Default::default(),
            parent_tiling: None,
            parent_pixel_ratio: None,
            parent_base: None,
            max_size: None,
            only: None,
            inputs: BTreeMap::new(),
            input_formats: BTreeMap::new(),
            input_bases: BTreeMap::new(),
            base_level_inputs: BTreeSet::new(),
            bitmap_formats: BTreeMap::new(),
            overrides: BTreeMap::new(),
            literal_inputs: Vec::new(),
            resource,
            cancel: None,
            pixels: None,
            pixel_limit_hit: None,
            depth: 0,
            registry: None,
            resource_root: None,
            resource_package: None,
        }
    }
}
