use crate::{Cache, Cooked, Options, now_ms};
use crate::{node_execution::cook_node, prepared_graph::PreparedGraph};
use craft_texture::Image;
use materialcraft_core::{Graph, Node, Package, Value};
use std::{
    collections::BTreeMap,
    sync::{Mutex, atomic::Ordering},
};

/// Resolve a document graph's output dimensions without allocating or cooking its textures.
pub fn graph_output_size(graph: &materialcraft_core::Graph, environment: materialcraft_core::EvaluationEnvironment) -> Result<[u32; 2], String> {
    if graph.output_size_function.is_none() {
        return Ok(graph.size_px());
    }
    let mut options = Options::new(&|_| None);
    options.environment = environment;
    let mut base = crate::ResolvedBaseParameters::graph(graph, &options);
    base.evaluate_graph_size(graph, &options, &graph_variables(graph, &options))?;
    Ok(base.size)
}

pub(crate) async fn cook_graph<'a>(
    package: &'a Package,
    graph_index: usize,
    options: &Options<'a>,
    cache: &Mutex<Cache>,
    calls: &crate::graph_calls::GraphCalls<'a>,
) -> Cooked {
    #[cfg(test)]
    if options.max_size == Some(1) {
        calls.properties.frames.fetch_add(1, Ordering::Relaxed);
    }
    let started_ms = now_ms();
    let mut cooked = Cooked::default();
    let Some(graph) = package.graphs.get(graph_index) else { return cooked };

    let (generation, history_limit) = {
        let mut history = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let generation = *calls.history_generation.get_or_init(|| {
            history.refresh_storage();
            history.generation
        });
        (generation, if generation == history.generation { history.limit() } else { 0 })
    };
    let cache_enabled = history_limit != 0;
    let mut sampling = crate::PreviewSampling::default();
    let session = options.session.as_ref().filter(|preview| cache_enabled && !calls.sliced() && preview.matches(graph_index, cache, options));
    let dirty = session.and_then(|preview| preview.resume(package, options, generation, &mut cooked, &mut sampling));
    if dirty.as_ref().is_some_and(Vec::is_empty) {
        cooked.parent_size = Some(graph.parent_size_px());
        if let Some(observer) = options.observer {
            cooked.scheduling_ms.clone_from(&observer.previous_ms);
        }
        cooked.ms = (now_ms() - started_ms) as f32;
        return cooked;
    }

    let variables = graph_variables(graph, options);
    let mut prepared = if let Some(order) = dirty {
        PreparedGraph::changed(package, graph, options, &variables, order)
    } else {
        let prepared = PreparedGraph::new(package, graph, options, &variables);
        cooked.preview_plan = session.and_then(|preview| preview.record(package, graph, &prepared, options.environment, generation));
        prepared
    };

    // Decide at the root so smaller producers stay on the same device as their consumers
    let host;
    let options = if options.depth == 0
        && !options.keep_device_outputs
        && let Some(executor) = options.blur_executor
        && !prepared.use_device(package, graph, options, executor)
    {
        host = Options { blur_executor: None, ..options.clone() };
        &host
    } else {
        options
    };

    sampling.context = (prepared.parent_base.size, prepared.parent_base.seed, options.max_size, options.preserve_preview_lookups);
    sampling.caller_format = options.parent_base.map(|base| base.format);
    let previous = options.previous_sampling.filter(|p| p.context == sampling.context);
    let mut device_graph = None;
    let mut source = options.probe_source.as_ref().map(|(id, result)| (*id, (**result).clone()));
    if let Some(roots) = &options.only
        && crate::switch_plan::eligible(package, graph, &prepared, options, calls)
    {
        let mut patterns = prepared.order.iter().filter_map(|&id| prepared.index.node(id)).filter(|node| node.def == "fx_map");
        let pattern = patterns.next();

        // Keep device errors and seed bindings without changing preview order
        if let Some(node) = pattern
            && options.observer.is_none()
            && options.editor.is_none()
            && patterns.next().is_none()
            && !options.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            let reuse = crate::cook_reuse::CookReuse::new(history_limit, false, generation);
            let result =
                cook_node(package, graph_index, calls, &prepared, node, &cooked, &reuse, &variables, options, None, cache, previous, &mut sampling).await;
            source = Some((node.id, result));
        }
        if (pattern.is_none() || source.is_some())
            && let Some(properties) =
                crate::switch_plan::properties(package, graph_index, source.as_ref().map(|(id, result)| (*id, result)), options, calls).await
        {
            crate::switch_plan::apply(&mut prepared, &properties);
            if !prepared.inactive.is_empty() {
                let needed = prepared.required_nodes(roots);
                prepared.order.retain(|id| needed.contains(id));
            }
            device_graph = crate::gray_filter_graph::GrayFilterGraph::new(&prepared, &properties, options);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let workers = if calls.sliced() { 1 } else { crate::branch_schedule::workers(&prepared, options) };
    #[cfg(target_arch = "wasm32")]
    let workers = 1;
    let reuse = crate::cook_reuse::CookReuse::new(history_limit, workers > 1, generation);
    if workers > 1 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let input_cache = Mutex::new(BTreeMap::new());
            let digests = &calls.digests;
            let properties = &calls.properties;
            let execute = |id, parents: &Cooked| {
                let mut partial_sampling = crate::PreviewSampling::default();
                if let Some((_, result)) = source.as_ref().filter(|(source_id, _)| *source_id == id) {
                    return Some((result.clone(), partial_sampling));
                }

                if let Some(result) = options.editor.as_ref().and_then(|e| e.reused(id, &mut partial_sampling)) {
                    return Some((result, partial_sampling));
                }

                let node = prepared.index.node(id)?;
                let input = input_image(graph, node, options, &mut input_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner)).cloned();
                partial_sampling.caller_format = options.parent_base.map(|base| base.format);
                let calls = crate::graph_calls::GraphCalls::for_graph(graph, &options.graph_stack, digests.clone(), properties.clone());
                let _ = calls.history_generation.set(generation);
                let result = calls.finish(
                    cook_node(
                        package,
                        graph_index,
                        &calls,
                        &prepared,
                        node,
                        parents,
                        &reuse,
                        &variables,
                        options,
                        input.as_ref(),
                        cache,
                        previous,
                        &mut partial_sampling,
                    ),
                    cache,
                )?;
                Some((result, partial_sampling))
            };
            cooked = crate::branch_schedule::run(&prepared, options, workers, &reuse, execute, &mut sampling, cooked);
        }
    } else {
        let nested = options.depth > 0 && options.only.is_some();
        if device_graph.is_none() && (options.editor.is_some() || nested) && crate::preview_batch::PreviewBatch::oversized(&prepared, options) {
            prepared.group_dependencies(nested);
        }

        if device_graph.is_some() {
            prepared.order.sort_by_key(|&id| prepared.index.node(id).is_none_or(|n| n.def != "input_grayscale"));
        } else if let Some(focus) = options.observer.and_then(|observer| observer.focus) {
            let wanted = prepared.required_nodes(&[focus]);
            prepared.order.sort_by_key(|id| !wanted.contains(id));
        }
        let mut readers = crate::readers::Readers::new(&prepared, options);
        let mut previews = BTreeMap::new();
        let mut batch = crate::preview_batch::PreviewBatch::new(&prepared, options);
        for (position, &id) in prepared.order.iter().enumerate() {
            calls.checkpoint().await;
            if options.cancel.is_some_and(|cancel| cancel.load(Ordering::Relaxed)) {
                cooked.cancelled = true;
                break;
            }

            let Some(node) = prepared.index.node(id) else { continue };
            if node.def != "input_grayscale"
                && let Some((output, result)) = device_graph.take().and_then(|group| group.run(&cooked, options, cache, generation))
            {
                if options.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                    cooked.cancelled = true;
                } else {
                    cooked.nodes.insert(output, result);
                }
                break;
            }

            let result = if let Some((_, result)) = source.take_if(|(source_id, _)| *source_id == id) {
                result
            } else if let Some(hit) = options.editor.as_ref().and_then(|e| e.reused(id, &mut sampling)) {
                hit
            } else {
                if let Some(batch) = &mut batch {
                    batch.prepare(position, options, &mut cooked, &reuse, &node.def);
                }
                let input = input_image(graph, node, options, &mut previews);
                cook_node(package, graph_index, calls, &prepared, node, &cooked, &reuse, &variables, options, input, cache, previous, &mut sampling).await
            };
            if options.cancel.is_some_and(|cancel| cancel.load(Ordering::Relaxed)) {
                cooked.cancelled = true;
                break;
            }

            if let Some(observer) = options.observer {
                (observer.finished)(id, &result);
            }
            cooked.nodes.insert(id, result);
            readers.finish(&prepared, options, id, &mut cooked, &reuse);
            if let Some(batch) = &mut batch {
                batch.observe(id, &cooked);
            }
        }
    }

    if cache_enabled {
        let mut cache = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if cache.generation == generation {
            for id in &prepared.order {
                if let Some(result) = cooked.nodes.get(id)
                    && !result.cached
                    && !result.outputs.iter().any(crate::NodeOutput::is_thumbnail)
                    && result.error.is_none()
                {
                    cache.put(result.key, result.outputs.clone(), result.output_bases.clone());
                }
            }
        }
    }

    if let Some(observer) = options.observer {
        cooked.scheduling_ms =
            cooked.nodes.iter().filter_map(|(id, node)| node.cached.then(|| observer.previous_ms.get(id).map(|ms| (*id, *ms))).flatten()).collect();
    }
    cooked.graph_base_error = prepared.base_error;
    if cooked.graph_base_error.is_some() {
        // Even an empty graph must re-evaluate its failed driver on the next cook
        cooked.preview_plan = None;
    }

    cooked.preview_source = options.editor.as_ref().map(|editor| editor.source.clone());
    cooked.parent_size = Some(options.parent_base.map_or_else(|| graph.parent_size_px(), |base| base.size));
    cooked.ms = (now_ms() - started_ms) as f32;
    if !sampling.is_empty() && !cooked.cancelled && cooked.nodes.values().all(|result| result.error.is_none()) {
        cooked.preview_sampling = Some(std::sync::Arc::new(sampling));
    }
    cooked
}

fn graph_variables(graph: &materialcraft_core::Graph, options: &Options) -> BTreeMap<String, Value> {
    // Exposed parameter values: the graph's own, then the caller's overrides
    let mut variables: BTreeMap<String, Value> =
        graph.exposed.iter().filter_map(|exposed| graph.input_value(&exposed.id).map(|value| (exposed.id.clone(), value.clone()))).collect();
    for (name, value) in &options.overrides {
        variables.insert(name.clone(), value.clone());
    }
    variables.insert("$time".into(), Value::Float(options.environment.time_seconds));
    variables.insert("$uvtile".into(), Value::Int2(options.environment.uv_tile));
    variables.insert("$normalformat".into(), Value::Int(options.environment.normal_format));
    variables.insert("$physicalsize".into(), Value::Float3(graph.physical_size));
    variables
}

fn input_image<'a>(graph: &Graph, node: &Node, options: &'a Options<'_>, previews: &'a mut BTreeMap<String, Option<Image>>) -> Option<&'a Image> {
    if !node.def.starts_with("input_") {
        return None;
    }

    let identifier = crate::identifier(node);
    if options.device_inputs.contains_key(&identifier) {
        return None;
    }
    if let Some(image) = options.inputs.get(&identifier) {
        return Some(image);
    }

    let resource = graph.input_images.get(&identifier)?;
    let space = if graph.input_images_from_file.contains(&identifier) {
        materialcraft_nodes::BitmapColorSpace::FromFile
    } else if graph.input_images_linear.contains(&identifier) {
        materialcraft_nodes::BitmapColorSpace::Linear
    } else {
        materialcraft_nodes::BitmapColorSpace::Srgb
    };

    // Nodes sharing an input also share its first lookup, including a missing preview
    previews.entry(identifier).or_insert_with(|| options.decode_resource(&space.resource_key(resource))).as_ref()
}
