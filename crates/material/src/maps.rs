//! From the bytes of a material file to the maps of one of its graphs.

use crate::graph_size::GraphSizes;
use crate::pictures::Pictures;
use crate::{Error, sbs};
use craft_texture::{Image, Kind};
use materialcraft_core::{BaseParameter, ComponentUsage, Graph, MAX_SIZE_LOG2, Node, NodeId, Package, SizeMode, UsageBinding};
use materialcraft_nodes::OutputValues;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The longest side of a map, in pixels.
pub const MAX_SIDE: u32 = 1 << MAX_SIZE_LOG2;

/// The most work that [`draw_maps`] does for one file.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Bytes of the file.
    pub file_bytes: u64,
    /// Bytes of the unpacked archive together with the bytes of the pictures and fonts in the documents.
    pub unpacked_bytes: u64,
    /// Nodes of the graph, with the nodes of its functions and patterns, of every graph it uses and of every function it
    /// calls. A graph that is used twice counts twice.
    pub nodes: u64,
    /// Levels of graphs that use other graphs and of functions that call other functions. No more than 256 are possible.
    pub levels: u32,
    /// Pixels that all nodes draw together, with the pixels of the decoded pictures.
    pub pixels: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { file_bytes: 256 << 20, unpacked_bytes: 512 << 20, nodes: 1_000_000, levels: 64, pixels: 1 << 32 }
    }
}

/// The maps of a graph, in linear light. A map that the graph has no output for is `None`. When an output packs several
/// maps into the channels of one image, each of them is a grayscale image here.
#[derive(Clone, Debug, Default)]
pub struct Maps {
    /// Base color in linear light.
    pub base_color: Option<Image>,
    /// Drawn in the direction the graph uses. No channel is flipped.
    pub normal: Option<Image>,
    /// Surface roughness.
    pub roughness: Option<Image>,
    /// Metalness of the surface.
    pub metallic: Option<Image>,
    /// Surface height.
    pub height: Option<Image>,
    /// Ambient occlusion of the surface.
    pub ambient_occlusion: Option<Image>,
    /// Surface opacity.
    pub opacity: Option<Image>,
    /// Warnings about reading and drawing the file, in English.
    pub warnings: Vec<String>,
}

impl Maps {
    fn slot(&mut self, usage: &str) -> Option<&mut Option<Image>> {
        Some(match usage {
            "baseColor" => &mut self.base_color,
            "normal" => &mut self.normal,
            "roughness" => &mut self.roughness,
            "metallic" => &mut self.metallic,
            "height" => &mut self.height,
            "ambientOcclusion" => &mut self.ambient_occlusion,
            "opacity" => &mut self.opacity,
            _ => return None,
        })
    }
}

/// Read an `.sbs` or `.mcraft` file and draw the maps of a graph at `size` pixels.
///
/// `graph` is the name of the graph, or its path when the graph is in a folder. `None` takes the first graph that has a
/// map, and graphs outside folders come before graphs in folders. A graph that is over a limit and can have a map ends
/// this search with its error.
///
/// Both sides of `size` are powers of two up to [`MAX_SIDE`]. Set `cancel` from another thread to stop: the flag is read
/// between nodes and while a node is drawn, and reading the file is not interrupted. Files outside the material file are
/// never read.
pub fn draw_maps(bytes: &[u8], graph: Option<&str>, size: [u32; 2], limits: &Limits, cancel: Option<&AtomicBool>) -> Result<Maps, Error> {
    if let Some(side) = size.into_iter().find(|side| !side.is_power_of_two() || *side > MAX_SIDE) {
        return Err(Error::Size(side));
    }
    let canceled = || is_canceled(cancel);
    if canceled() {
        return Err(Error::Canceled);
    }

    let sbs::SbsRead { pkg: mut package, warnings } = read(bytes, limits)?;
    if canceled() {
        return Err(Error::Canceled);
    }
    let mut sizes = GraphSizes::new(&package, limits);
    let mut candidates = Vec::new();
    let mut refused = Error::NoMaps;
    for index in named_graphs(&package, graph)? {
        if let Err(error) = sizes.check(index) {
            if graph.is_none() && !package.graph(index).is_ok_and(may_have_maps) {
                continue;
            }
            refused = error;
            break;
        }
        candidates.push(index);
    }
    let used = sizes.used();
    if !crate::links::link(&mut package, &used, limits.levels.min(materialcraft_eval::MAX_DEPTH), &canceled) {
        return Err(Error::Canceled);
    }
    // The kind of an output can depend on the graphs that are used, so it is read after the links are set
    for index in candidates {
        let graph = package.graph(index).map_err(|error| Error::Graph(error.to_string()))?;
        let outputs = map_outputs(graph);
        if !outputs.is_empty() {
            let mut maps = Maps { warnings, ..Maps::default() };
            warn_selectors(graph, &mut maps.warnings);
            set_size(package.graph_mut(index).map_err(|error| Error::Graph(error.to_string()))?, size);
            return draw(&package, index, limits, cancel, maps, outputs);
        }
    }
    Err(refused)
}

fn read(bytes: &[u8], limits: &Limits) -> Result<sbs::SbsRead, Error> {
    if bytes.len() as u64 > limits.file_bytes {
        return Err(Error::FileTooLarge { bytes: bytes.len() as u64, limit: limits.file_bytes });
    }
    let budget = Cell::new(limits.unpacked_bytes);
    let read = if crate::project::is_archive(bytes) {
        crate::project::read(bytes, "file", &budget)
    } else {
        sbs::read_sbs(bytes, "file.sbs", &|_| None, &budget)
    };
    read.map_err(|error| Error::File(error.to_string()))
}

/// An output that shows a map, and the channel of its image that holds the map. `None` is the whole image.
#[derive(Clone, Copy)]
struct MapOutput {
    node: NodeId,
    channel: Option<usize>,
}

fn usage_rows(node: &Node) -> &[UsageBinding] {
    node.port_metadata.as_ref().map_or(&[], |metadata| metadata.usages.as_slice())
}

fn selector(row: &UsageBinding) -> &str {
    row.components.as_deref().unwrap_or_default().trim()
}

fn component_channel(selector: &str) -> Option<usize> {
    ["R", "G", "B", "A"].iter().position(|channel| selector.eq_ignore_ascii_case(channel))
}

/// The usages of an output that are maps. The main usage is the first.
fn map_usages(node: &Node) -> impl Iterator<Item = (&'static str, Option<usize>)> + '_ {
    let rows = usage_rows(node);
    let main = (materialcraft_eval::output_usage(node), rows.first().and_then(|row| component_channel(selector(row))));
    let others = rows.iter().skip(1).map(|row| (ComponentUsage::from_index(ComponentUsage::index(&row.name)).id, component_channel(selector(row))));
    [main].into_iter().chain(others).filter(|(usage, _)| Maps::default().slot(usage).is_some())
}

fn warn_selectors(graph: &Graph, warnings: &mut Vec<String>) {
    for node in graph.nodes.iter().filter(|node| node.def == "output") {
        for row in usage_rows(node) {
            let component = selector(row);
            if !component.is_empty()
                && component_channel(component).is_none()
                && !["RGB", "RGBA"].iter().any(|valid| component.eq_ignore_ascii_case(valid))
            {
                warnings.push(format!("Output usage `{}` has an unknown component selector `{component}`. The whole image is used.", row.name));
            }
        }
    }
}

/// Whether any tagged output could be an image before linking.
fn may_have_maps(graph: &Graph) -> bool {
    let mut values = OutputValues::new(graph, false);
    graph.nodes.iter().any(|node| node.def == "output" && map_usages(node).next().is_some() && !values.is_value(node.id, "output"))
}

/// The first image with a main usage wins, followed by the first image with a secondary usage.
fn map_outputs(graph: &Graph) -> BTreeMap<&'static str, MapOutput> {
    let mut values = OutputValues::new(graph, true);
    let mut secondary = BTreeMap::new();
    let mut outputs = BTreeMap::new();
    for node in graph.nodes.iter().filter(|node| node.def == "output") {
        let main = materialcraft_eval::output_usage(node);
        for (usage, channel) in map_usages(node) {
            if outputs.contains_key(usage) || (usage != main && secondary.contains_key(usage)) {
                continue;
            }
            if values.is_value(node.id, "output") {
                break;
            }
            let target = if usage == main { &mut outputs } else { &mut secondary };
            target.insert(usage, MapOutput { node: node.id, channel });
        }
    }
    for (usage, output) in secondary {
        outputs.entry(usage).or_insert(output);
    }
    outputs
}

/// The graph with this name, or without a name every graph that has an output with the usage of a map.
fn named_graphs(package: &Package, name: Option<&str>) -> Result<Vec<usize>, Error> {
    if let Some(name) = name {
        let (index, _) = package.graph_by_name(name).ok_or_else(|| Error::Graph(format!("the file has no graph `{name}`")))?;
        return Ok(vec![index]);
    }
    let has_map = |graph: &Graph| graph.nodes.iter().any(|node| node.def == "output" && map_usages(node).next().is_some());
    Ok(package.graphs.iter().enumerate().filter(|(_, graph)| has_map(graph)).map(|(index, _)| index).collect())
}

/// One channel of an image as a grayscale image. Grayscale has equal color channels and opaque alpha.
fn channel_of(image: &Image, channel: Option<usize>) -> Image {
    match channel {
        Some(channel) if image.kind() == Kind::Color => image.map(Kind::Gray, |pixel| [pixel.get(channel).copied().unwrap_or(0.0); 4]),
        Some(3) => Image::filled(image.width(), image.height(), Kind::Gray, [1.0; 4]),
        _ => image.clone(),
    }
}

/// Draw the graph and all its outputs at `size`. A node with a size of its own keeps it, and the output resamples.
fn set_size(graph: &mut Graph, size: [u32; 2]) {
    graph.size = size.map(u32::ilog2);
    graph.output_size_function = None;
    graph.absolute_output_size = None;
    graph.relative_output_size = None;
    for output in graph.nodes.iter_mut().filter(|node| node.def == "output") {
        output.disabled = false;
        output.base.size_mode = SizeMode::RelativeToParent;
        output.base.size = [0, 0];
        output.base.functions.remove(&BaseParameter::OutputSize);
    }
}

fn draw(
    package: &Package,
    index: usize,
    limits: &Limits,
    cancel: Option<&AtomicBool>,
    mut maps: Maps,
    outputs: BTreeMap<&'static str, MapOutput>,
) -> Result<Maps, Error> {
    let graph = package.graph(index).map_err(|error| Error::Graph(error.to_string()))?;
    let pixels = AtomicU64::new(limits.pixels);
    let pictures = Pictures::new(package, &pixels, cancel);
    let decoder = |name: &str| pictures.decode(name);
    let mut options = materialcraft_eval::Options::new(&decoder);
    let pixel_limit_hit = AtomicBool::new(false);
    options.pixel_limit_hit = Some(&pixel_limit_hit);
    options.only = Some(outputs.values().map(|output| output.node).collect());
    options.pixels = Some(&pixels);
    options.cancel = cancel;

    let cooked = materialcraft_eval::cook(package, index, &options, &Mutex::new(materialcraft_eval::Cache::default()));
    if cooked.canceled || is_canceled(cancel) {
        return Err(Error::Canceled);
    }
    if pictures.over_limit() || pixel_limit_hit.load(Ordering::Relaxed) {
        return Err(Error::TooManyPixels { limit: limits.pixels });
    }
    let failed = pictures.into_failed();
    fill_maps(graph, &cooked, outputs, &mut maps, cancel).map_err(|error| match error {
        Error::Draw(mut message) => {
            for warning in &failed {
                message.push('\n');
                message.push_str(warning);
            }
            Error::Draw(message)
        }
        other => other,
    })?;
    maps.warnings.extend(failed);
    Ok(maps)
}

fn is_canceled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

fn fill_maps(
    graph: &Graph,
    cooked: &materialcraft_eval::Cooked,
    outputs: BTreeMap<&'static str, MapOutput>,
    maps: &mut Maps,
    cancel: Option<&AtomicBool>,
) -> Result<(), Error> {
    if let Some((_, error)) = &cooked.graph_base_error {
        return Err(Error::Draw(error.clone()));
    }
    // The first node in drawing order is the cause, and the nodes after it have no input.
    if let Some(error) = graph.topo_order().into_iter().filter_map(|id| cooked.nodes.get(&id)).find_map(|node| node.error.as_ref()) {
        return Err(Error::Draw(error.clone()));
    }
    for (usage, output) in outputs {
        if is_canceled(cancel) {
            return Err(Error::Canceled);
        }
        let image = cooked.image(output.node, 0).ok_or_else(|| Error::Draw(format!("the {usage} output has no image")))?;
        if let Some(slot) = maps.slot(usage) {
            *slot = Some(channel_of(image, output.channel));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "maps.test.rs"]
mod tests;
