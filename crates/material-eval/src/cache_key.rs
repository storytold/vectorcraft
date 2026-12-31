use crate::{Cache, identifier};
use craft_texture::Image;
#[cfg(test)]
use materialcraft_core::Package;
use materialcraft_core::{Node, Value};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;

const MAX_INPUT_FINGERPRINTS: usize = 128;

pub(crate) fn image_key(image: &Image, cache: &Mutex<Cache>) -> u64 {
    let (buffer, _, _) = crate::expandable_plane::allocation(image);
    let buffer_id = buffer.as_ptr().cast::<()>() as usize;
    let shape = (image.width(), image.height(), image.channels());
    let history = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let generation = history.generation;
    if let Some(key) = history.input_hashes.get(&buffer_id).and_then(|saved| (saved.shape == shape && saved.buffer.ptr_eq(&buffer)).then_some(saved.key)) {
        return key ^ hash_of(&image.integer_sampling());
    }

    drop(history);
    let mut hasher = DefaultHasher::new();
    let channels = image.channels();
    let samples = image.width() as usize * image.height() as usize * channels;
    (shape, samples).hash(&mut hasher);

    // Carry an odd sample between chunks so packed and expanded images hash identically
    let mut pending = None;
    let mut pair = |a: u32, b: u32| hasher.write_u64(u64::from(a) | u64::from(b) << 32);
    image.visit_float_samples(|mut values| {
        if let Some(first) = pending
            && let Some((next, rest)) = values.split_first()
        {
            pair(first, next.to_bits());
            pending = None;
            values = rest;
        }
        let (pairs, last) = values.as_chunks::<2>();
        for &[a, b] in pairs {
            pair(a.to_bits(), b.to_bits());
        }
        if let [value] = last {
            pending = Some(value.to_bits());
        }
    });
    if let Some(value) = pending {
        hasher.write_u32(value);
    }

    let key = hasher.finish();
    let mut cache = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if cache.generation != generation || !cache.enabled() {
        return key ^ hash_of(&image.integer_sampling());
    }
    if cache.input_hashes.len() >= MAX_INPUT_FINGERPRINTS {
        cache.input_hashes.retain(|_, saved| saved.buffer.strong_count() > 0);
        if cache.input_hashes.len() >= MAX_INPUT_FINGERPRINTS {
            cache.input_hashes.clear();
        }
    }

    cache.input_hashes.insert(buffer_id, crate::input_fingerprint::InputFingerprint { buffer, shape, key });
    key ^ hash_of(&image.integer_sampling())
}

pub(crate) fn hash_of(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
pub(crate) fn graph_tree_hash(package: &Package, graph_index: usize) -> u64 {
    crate::graph_digests::GraphDigests::default().get(package, package, graph_index)
}

// These kernels consume only resolved parameters, connected planes and geometry
// Parameter functions and inspection still receive the current seed
pub(crate) fn seed_independent(definition: &str) -> bool {
    matches!(
        definition,
        "uniform"
            | "input_color"
            | "input_grayscale"
            | "input_value"
            | "bitmap"
            | "blend"
            | "blur"
            | "directional_blur"
            | "warp"
            | "directional_warp"
            | "curve"
            | "levels"
            | "emboss"
            | "sharpen"
            | "hsl"
            | "normal"
            | "channels_shuffle"
            | "grayscale_conversion"
            | "distance"
            | "gradient_map"
            | "gradient_dynamic"
            | "transformation"
            | "dot"
            | "output"
    )
}

pub(crate) fn resource_parameter(node: &Node) -> &'static str {
    if node.def == "text" { "fontdata" } else { "resource" }
}

/// The compiler consumes one reference marker on getters. Is Defined uses the literal name.
pub(crate) fn variable_read(node: &materialcraft_core::FunctionNode) -> Option<&str> {
    let Some(Value::Text(name)) = &node.value else { return None };
    if node.op.starts_with("get_") { Some(name.strip_prefix('%').unwrap_or(name)) } else { (node.op == "isdefined").then_some(name) }
}

pub(crate) fn variable_key(node: &Node, parameters: &BTreeMap<String, Value>, variables: &dyn materialcraft_nodes::GraphVariables) -> (u64, bool) {
    let mut uses_random = false;
    let mut hasher = DefaultHasher::new();
    let mut names = std::collections::BTreeSet::new();
    let mut pending: Vec<&Value> = parameters.values().collect();
    let mut bodies = BTreeMap::new();
    while let Some(value) = pending.pop() {
        match value {
            // JSON represents all non-finite numbers as null. Their signs change pattern blending.
            Value::Float(v) if !v.is_finite() => v.to_bits().hash(&mut hasher),
            Value::Function(graph) => {
                let mut pending = vec![graph.as_ref()];
                while let Some(graph) = pending.pop() {
                    serde_json::to_string(graph).unwrap_or_default().hash(&mut hasher);
                    for function_node in &graph.nodes {
                        uses_random |= function_node.op == "rand";
                        // Resolved call defaults are omitted from graph serialization
                        if let Some(instance) = &function_node.instance {
                            serde_json::to_string(&instance.defaults).unwrap_or_default().hash(&mut hasher);
                        }

                        match &function_node.source {
                            Some(Ok(source)) => {
                                // Hash a shared body once, with a stable reference number at every call site
                                let next = bodies.len() + 1;
                                let id = bodies.entry(std::sync::Arc::as_ptr(source)).or_insert_with(|| {
                                    pending.push(source.as_ref());
                                    next
                                });
                                id.hash(&mut hasher);
                            }
                            Some(Err(error)) => (usize::MAX, error).hash(&mut hasher),
                            None => 0_usize.hash(&mut hasher),
                        }
                        if let Some(name) = variable_read(function_node) {
                            names.insert(name);
                        }
                    }
                }
            }
            Value::PatternGraph(graph) => {
                pending.extend(graph.nodes.iter().flat_map(|node| node.parameters.values()));
            }
            _ => {}
        }
    }

    let input_identifier = identifier(node);
    if node.def == "input_value" {
        names.insert(&input_identifier);
    }

    uses_random |= names.contains("$randomseed");
    for name in names {
        name.hash(&mut hasher);
        variables.get(name).map(|value| serde_json::to_string(value).unwrap_or_default()).hash(&mut hasher);
        variables.literal_inputs().iter().any(|input| input == name).hash(&mut hasher);
        if node.def == "fx_map" {
            variables.assigned_integers().iter().any(|input| input == name).hash(&mut hasher);
        }
    }

    (hasher.finish(), uses_random)
}
