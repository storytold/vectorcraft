use materialcraft_core::{Graph, Node};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Mutex, PoisonError};

/// Cache only immutable graph content. The registry, resource bytes and linked
/// graphs are resolved again even when this snapshot is still alive.
pub(super) fn fingerprint(graph: &Graph, history: Option<&Mutex<crate::Cache>>) -> u64 {
    const MAX_SNAPSHOTS: usize = 256;
    let Some(history) = history else { return digest(graph) };
    let snapshot = graph.weak_snapshot();
    let address = snapshot.as_ptr() as usize;
    let generation = {
        let cache = history.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((saved, hash)) = cache.graph_hashes.get(&address)
            && saved.ptr_eq(&snapshot)
        {
            return *hash;
        }

        cache.generation
    };

    let hash = digest(graph);
    let mut cache = history.lock().unwrap_or_else(PoisonError::into_inner);
    if cache.enabled() && cache.generation == generation {
        if cache.graph_hashes.len() >= MAX_SNAPSHOTS {
            cache.graph_hashes.retain(|_, (owner, _)| owner.strong_count() > 0);
        }
        if cache.graph_hashes.len() < MAX_SNAPSHOTS {
            cache.graph_hashes.insert(address, (snapshot, hash));
        }
    }
    hash
}

/// Content used by a linked cook. Exhaustive patterns make a new model field a deliberate
/// cache decision. Nested parameter data keeps its own semantics, including gradient positions.
fn digest(graph: &Graph) -> u64 {
    let mut hasher = DefaultHasher::new();
    let mut bytes = Vec::new();
    if write_graph_cook_content(graph, &mut bytes).is_err() {
        // Preserve the full model key for a representation we cannot project.
        serde_json::to_string(graph).unwrap_or_default().hash(&mut hasher);
    } else {
        bytes.hash(&mut hasher);
    }
    hasher.finish()
}

/// Write the graph fields used by a cook to a content key, excluding editor layout.
pub fn write_graph_cook_content(graph: &Graph, bytes: &mut impl std::io::Write) -> serde_json::Result<()> {
    let materialcraft_core::GraphData {
        name,
        dependency_aliases: _,
        folder,
        function,
        function_type,
        nodes,
        connections,
        size,
        absolute_output_size,
        relative_output_size,
        output_size_function,
        format,
        seed,
        seed_mode,
        seed_function,
        pixel_size,
        pixel_size_mode,
        pixel_ratio,
        pixel_ratio_mode,
        tiling,
        tiling_mode,
        physical_size,
        exposed,
        inputs,
        presets,
        input_images,
        input_images_linear,
        input_images_from_file,
        attributes,
        material_model: _,
        icon: _,
        template: _,
        metadata: _,
        exclude_from_publication: _,
        primary_input,
        frames: _,
        comments: _,
        pins: _,
        next_id: _,
    } = &**graph;
    serde_json::to_writer(
        &mut *bytes,
        &(
            (name, folder, function, function_type, connections),
            (size, absolute_output_size, relative_output_size, output_size_function, format),
            (seed, seed_mode, seed_function, pixel_size, pixel_size_mode, pixel_ratio, pixel_ratio_mode, tiling, tiling_mode, physical_size),
            (exposed, inputs, presets, input_images, input_images_linear, input_images_from_file, attributes, primary_input),
        ),
    )?;
    for node in nodes {
        let Node {
            id,
            def,
            instance,
            dependency_aliases: _,
            label,
            automatic_output_label: _,
            pos: _,
            params,
            bindings,
            functions,
            input_values,
            image_inputs: _,
            port_metadata: _,
            portal: _,
            base,
            disabled,
        } = node;
        let defaults = instance.as_ref().map(|instance| &instance.defaults);
        serde_json::to_writer(&mut *bytes, &(id, def, instance, defaults, label, params, bindings, functions, input_values, base, disabled))?;
    }
    Ok(())
}
