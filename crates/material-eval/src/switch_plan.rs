use crate::{Cache, Cooked, Options, prepared_graph::PreparedGraph};
use craft_texture::Image;
use materialcraft_core::{Connection, Graph, Node, OutputFormat, Package, Value};
use materialcraft_nodes::ops::SWITCH_BLEND_MODE;
use std::{collections::HashSet, sync::Mutex};

pub(crate) fn switch(node: &Node) -> bool {
    // A cropped Switch reads both branches: the background shows outside the area
    node.def == "blend"
        && materialcraft_nodes::atomic::blend_crop(&node.params).is_none()
        && !node.bindings.contains_key("crop")
        && !node.functions.contains_key("crop")
        && !node.functions.contains_key("crop_shape")
        && !node.bindings.contains_key("crop_shape")
        && (node.params.get("mode").and_then(Value::as_i32) == Some(SWITCH_BLEND_MODE)
            || node.bindings.contains_key("mode")
            || node.functions.contains_key("mode"))
}

// These filters store every sample at their declared precision. A raw caller image can contain NaNs
fn stores_samples(node: &Node) -> bool {
    match node.def.as_str() {
        "uniform" | "blend" | "directional_warp" | "warp" | "blur" | "levels" | "grayscale_conversion" | "transformation" => true,
        "directional_blur" => {
            // A one-texel blur can skip angle validation when its projected radius vanishes
            !node.bindings.contains_key("angle")
                && !node.functions.contains_key("angle")
                && node.params.get("angle").and_then(Value::as_f32).is_none_or(|angle| (angle * std::f32::consts::TAU).is_finite())
        }
        _ => false,
    }
}

// These image operations choose their output properties and scalar parameters before reading pixels
// Inspect reachable instance definitions as well, including local references in an external package
pub(crate) struct PropertyCache {
    #[cfg(test)]
    pub(crate) frames: std::sync::atomic::AtomicUsize,
    images: Mutex<Cache>,
    image_only: Mutex<HashSet<usize>>,
}
impl Default for PropertyCache {
    fn default() -> Self {
        Self {
            #[cfg(test)]
            frames: Default::default(),
            images: Mutex::new(Cache::new(1 << 20)),
            image_only: Mutex::default(),
        }
    }
}

fn image_only(registry: &Package, package: &Package, root: &Graph, prepared: &PreparedGraph<'_>, known: &Mutex<HashSet<usize>>) -> bool {
    let mut known = known.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut seen = HashSet::new();
    let mut pending = vec![(package, root)];
    let partial = prepared.order.len() != root.nodes.len();
    while let Some((source, graph)) = pending.pop() {
        let id = std::ptr::from_ref(graph) as usize;
        if known.contains(&id) || !seen.insert(id) {
            continue;
        }
        if !graph.input_images.is_empty() {
            return false;
        }
        let supported = |node: &Node| {
            if node.disabled || !node.input_values.is_empty() {
                return false;
            }
            match node.def.as_str() {
                "input_grayscale" | "input_color" | "output" | "gradient_map" => true,
                // Only this frame can supply the evaluated generator. A caller probing through an
                // instance must never traverse an FX program at scratch resolution.
                "fx_map" => std::ptr::eq(graph, root) && prepared.index.incoming(node.id).is_empty(),
                "graph_instance" => {
                    let Some((child, _, graph)) = crate::graph_instance::resolve(registry, source, node) else { return false };
                    pending.push((child, graph));
                    true
                }
                _ => stores_samples(node),
            }
        };
        if partial && std::ptr::eq(graph, root) {
            // A disconnected operation must neither veto the probe nor earn a whole-graph cache entry
            if !prepared.order.iter().filter_map(|&id| prepared.index.node(id)).all(supported) {
                return false;
            }
        } else if !graph.nodes.iter().all(supported) {
            return false;
        }
    }
    if partial || root.nodes.iter().any(|node| node.def == "fx_map") {
        seen.remove(&(std::ptr::from_ref(root) as usize));
    }
    known.extend(seen);
    true
}

pub(crate) fn eligible(
    package: &Package,
    graph: &Graph,
    prepared: &PreparedGraph<'_>,
    options: &Options<'_>,
    calls: &crate::graph_calls::GraphCalls<'_>,
) -> bool {
    // Editor thumbnails verify the original full-graph key, including both Switch inputs
    !options.replay
        && options.only.is_some()
        && options.max_size != Some(1)
        && prepared.order.iter().filter_map(|&id| prepared.index.node(id)).any(switch)
        && image_only(options.registry.unwrap_or(package), package, graph, prepared, &calls.properties.image_only)
}

pub(crate) async fn properties(
    package: &Package,
    graph_index: usize,
    source: Option<(materialcraft_core::NodeId, &crate::NodeResult)>,
    options: &Options<'_>,
    calls: &crate::graph_calls::GraphCalls<'_>,
) -> Option<Cooked> {
    let probe_source = if let Some((id, result)) = source {
        if result.error.is_some() {
            return None;
        }
        let (_, kind) = result.outputs.first()?.image_info()?;
        let image = Image::filled(1, 1, kind, [0.0; 4]).with_integer_sampling(normalized(result.base.format));
        let mut sample = result.clone();
        sample.outputs = std::sync::Arc::new(vec![crate::NodeOutput::Image(image)]);
        Some((id, std::sync::Arc::new(sample)))
    } else {
        None
    };
    // Parameter functions see the authored size, seed and bindings. Only the scratch raster is one texel
    let inputs = options
        .inputs
        .iter()
        .map(|(name, image)| (name.clone(), Image::filled(1, 1, image.kind(), [0.0; 4]).with_integer_sampling(image.integer_sampling())))
        .chain(options.device_inputs.iter().filter_map(|(name, (output, _))| {
            let crate::NodeOutput::Device(image) = output else { return None };
            Some((name.clone(), Image::filled(1, 1, image.kind, [0.0; 4]).with_integer_sampling(true)))
        }))
        .collect();
    let probe = Options {
        max_size: Some(1),
        probe_source,
        inputs,
        device_inputs: Default::default(),
        observer: None,
        previous_sampling: None,
        blur_executor: None,
        device_work: None,
        gpu_progress: None,
        ..options.clone()
    };
    // Descendant probes reuse one-texel instance outputs from this traversal, outside the document history.
    let cooked = Box::pin(crate::graph_calls::cook_with_digests(
        package,
        graph_index,
        &probe,
        &calls.properties.images,
        calls.slice_ms,
        calls.digests.clone(),
        calls.properties.clone(),
    ))
    .await;
    (!cooked.cancelled && cooked.nodes.values().all(|result| result.error.is_none())).then_some(cooked)
}

fn normalized(format: OutputFormat) -> bool {
    matches!(format, OutputFormat::Inherit | OutputFormat::U8 | OutputFormat::U16)
}

fn stored_gray(prepared: &PreparedGraph<'_>, edge: &Connection, properties: &Cooked) -> Option<crate::ResolvedBaseParameters> {
    let node = prepared.index.node(edge.from)?;
    if !stores_samples(node) || prepared.ports(node.id).1.first()?.id != edge.from_port {
        return None;
    }
    let result = properties.nodes.get(&node.id)?;
    let base = result.output_base(0)?;
    (normalized(base.format) && result.outputs.first()?.as_image()?.is_gray()).then_some(base)
}

pub(crate) fn apply(prepared: &mut PreparedGraph<'_>, properties: &Cooked) {
    // The host probe already evaluated every reachable opacity, including fractional weights
    prepared.probed_switches = true;
    for &id in &prepared.order {
        let Some(node) = prepared.index.node(id) else { continue };
        if !switch(node) || prepared.index.input_of(id, "mask").is_some() {
            continue;
        }
        let Some(result) = properties.nodes.get(&id) else { continue };
        if result.parameters.get("mode").and_then(Value::as_i32) != Some(SWITCH_BLEND_MODE) || !normalized(result.base.format) {
            continue;
        }
        let Some(opacity) = result.parameters.get("opacity").and_then(Value::as_f32).filter(|v| v.is_finite()) else { continue };
        let Some(foreground) = prepared.index.input_of(id, "foreground") else { continue };
        let Some(background) = prepared.index.input_of(id, "background") else { continue };
        let (Some(fg), Some(bg)) = (stored_gray(prepared, foreground, properties), stored_gray(prepared, background, properties)) else { continue };
        if opacity >= 1.0 {
            prepared.inactive.insert(id, (background, bg));
        } else if opacity <= 0.0 {
            prepared.inactive.insert(id, (foreground, fg));
        }
    }
}
