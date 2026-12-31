use craft_texture::Image;
use materialcraft_core::{NodeId, OutputFormat, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;

/// What to cook and how
#[derive(Clone)]
pub struct Options<'a> {
    /// Scheduling and delivery of completed nodes in the displayed graph.
    pub observer: Option<&'a crate::CookObserver<'a>>,
    /// Live count of completed device operations in the observed graph and its instances
    pub gpu_progress: Option<&'a std::sync::atomic::AtomicUsize>,
    pub blur_executor: Option<&'a dyn materialcraft_nodes::atomic::BlurExecutor>,
    /// The desktop viewport can sample a material output on the cook device
    pub keep_device_outputs: bool,
    pub(crate) editor: Option<std::sync::Arc<crate::editor_preview::EditorPreview>>,
    pub(crate) session: Option<crate::preview_plan::SessionPreview<'a>>,
    pub(crate) replay: bool,
    /// One-texel stand-in for a generator already evaluated by the enclosing instance.
    pub(crate) probe_source: Option<(NodeId, std::sync::Arc<crate::NodeResult>)>,
    pub(crate) device_work: Option<&'a std::sync::Mutex<crate::GpuWork>>,
    pub environment: materialcraft_core::EvaluationEnvironment,
    pub parent_tiling: Option<[bool; 2]>,
    pub parent_pixel_ratio: Option<i32>,
    pub parent_base: Option<crate::ResolvedBaseParameters>,
    /// Cap on the larger side of each output. `None` cooks at full size.
    pub max_size: Option<u32>,
    /// Allow internal, fixed bitmap lookups to retain their shape within the preview's square pixel budget.
    pub preserve_preview_lookups: bool,
    /// Cook only these nodes and what they depend on (`None` = the whole graph)
    pub only: Option<Vec<NodeId>>,
    /// Images for the graph's input nodes, by identifier (graph instances)
    pub inputs: BTreeMap<String, Image>,
    /// GPU image arguments and their producer keys, carried through nested graphs.
    pub(crate) device_inputs: BTreeMap<String, (crate::NodeOutput, u64)>,
    /// Upstream storage precision for caller-supplied images. Unspecified floating inputs use full precision.
    pub input_formats: BTreeMap<String, OutputFormat>,
    /// Resolved source properties for each image wired to a graph instance.
    pub input_bases: BTreeMap<String, crate::ResolvedBaseParameters>,
    /// Caller textures which have only their base level when passed through an instance.
    pub base_level_inputs: BTreeSet<String>,
    /// Previously accepted samples for this editor graph. Full cooks start without editor state.
    pub previous_sampling: Option<&'a crate::PreviewSampling>,
    pub(crate) preview_input_keys: BTreeMap<String, u64>,
    /// Original storage of decoded external files. Wired graph inputs use their upstream format.
    pub bitmap_formats: BTreeMap<String, OutputFormat>,
    /// Values for the graph's exposed parameters (graph instances), over the graph's own
    pub overrides: BTreeMap<String, Value>,
    /// Exposed inputs whose fixed instance arguments can be folded during function evaluation.
    pub literal_inputs: Vec<String>,
    /// Decodes a package resource (bitmap) by name
    pub resource: &'a crate::ResourceDecoder<'a>,
    /// Set from another thread to stop between nodes
    pub cancel: Option<&'a AtomicBool>,
    pub depth: u32,
    /// Graph addresses being cooked around this one, outermost first (cycle detection)
    pub graph_stack: Vec<usize>,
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

    pub fn new(resource: &'a crate::ResourceDecoder<'a>) -> Options<'a> {
        Options {
            observer: None,
            gpu_progress: None,
            blur_executor: None,
            keep_device_outputs: false,
            editor: None,
            session: None,
            replay: false,
            probe_source: None,
            device_work: None,
            environment: Default::default(),
            parent_tiling: None,
            parent_pixel_ratio: None,
            parent_base: None,
            max_size: None,
            preserve_preview_lookups: false,
            only: None,
            inputs: BTreeMap::new(),
            device_inputs: BTreeMap::new(),
            input_formats: BTreeMap::new(),
            input_bases: BTreeMap::new(),
            base_level_inputs: BTreeSet::new(),
            previous_sampling: None,
            preview_input_keys: BTreeMap::new(),
            bitmap_formats: BTreeMap::new(),
            overrides: BTreeMap::new(),
            literal_inputs: Vec::new(),
            resource,
            cancel: None,
            depth: 0,
            graph_stack: Vec::new(),
            registry: None,
            resource_root: None,
            resource_package: None,
        }
    }
}
