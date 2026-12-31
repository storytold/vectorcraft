use crate::{Cache, Cooked, Options};
use crate::{node_execution::cook_node, prepared_graph::PreparedGraph};
use craft_texture::Image;
use materialcraft_core::{Graph, Node, Package, Value};
use std::{collections::BTreeMap, sync::Mutex};

pub(crate) async fn cook_graph<'a>(
    package: &'a Package,
    graph_index: usize,
    options: &Options<'a>,
    cache: &Mutex<Cache>,
    calls: &crate::graph_calls::GraphCalls<'a>,
) -> Cooked {
    #[cfg(test)]
    if options.max_size == Some(1) {
        calls.properties.frames.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let mut cooked = Cooked::default();
    let Some(graph) = package.graphs.get(graph_index) else { return cooked };

    let history_limit = {
        let mut history = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        history.refresh_storage();
        history.limit()
    };
    let variables = graph_variables(graph, options);
    let mut prepared = PreparedGraph::new(package, graph, options, &variables);
    let mut source = options.probe_source.as_ref().map(|(id, result)| (*id, (**result).clone()));
    if let Some(roots) = &options.only
        && crate::switch_plan::eligible(package, graph, &prepared, options, calls)
    {
        let mut patterns = prepared.order.iter().filter_map(|&id| prepared.index.node(id)).filter(|node| node.def == "fx_map");
        let pattern = patterns.next();

        // The probe reads the drawn pattern's properties, and the cook below uses the same pattern
        if let Some(node) = pattern
            && patterns.next().is_none()
            && !options.canceled()
        {
            let reuse = crate::cook_reuse::CookReuse::new(history_limit);
            let result = cook_node(package, graph_index, calls, &prepared, node, &cooked, &reuse, &variables, options, None, cache).await;
            source = Some((node.id, result));
        }
        if (pattern.is_none() || source.is_some())
            && let Some(properties) =
                crate::switch_plan::properties(package, graph_index, source.as_ref().map(|(id, result)| (*id, result)), options, calls)
        {
            crate::switch_plan::apply(&mut prepared, &properties);
            if !prepared.inactive.is_empty() {
                let needed = prepared.required_nodes(roots);
                prepared.order.retain(|id| needed.contains(id));
            }
        }
    }
    let reuse = crate::cook_reuse::CookReuse::new(history_limit);
    if options.only.is_some() {
        prepared.group_dependencies();
    }

    let mut readers = crate::readers::Readers::new(&prepared, options);
    let mut decoded = BTreeMap::new();
    for &id in &prepared.order {
        if options.canceled() {
            cooked.canceled = true;
            break;
        }

        let Some(node) = prepared.index.node(id) else { continue };
        let result = if let Some((_, result)) = source.take_if(|(source_id, _)| *source_id == id) {
            result
        } else {
            let input = input_image(graph, node, options, &mut decoded);
            cook_node(package, graph_index, calls, &prepared, node, &cooked, &reuse, &variables, options, input, cache).await
        };
        if options.canceled() {
            cooked.canceled = true;
            break;
        }

        cooked.nodes.insert(id, result);
        readers.finish(&prepared, id, &mut cooked, &reuse);
    }

    if history_limit != 0 {
        let mut cache = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for id in &prepared.order {
            if let Some(result) = cooked.nodes.get(id)
                && !result.cached
                && result.error.is_none()
            {
                cache.put(result.key, result.outputs.clone(), result.output_bases.clone());
            }
        }
    }

    cooked.graph_base_error = prepared.base_error;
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

fn input_image<'a>(graph: &Graph, node: &Node, options: &'a Options<'_>, decoded: &'a mut BTreeMap<String, Option<Image>>) -> Option<&'a Image> {
    if !node.def.starts_with("input_") {
        return None;
    }

    let identifier = crate::identifier(node);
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

    // Nodes sharing an input also share its first lookup, including a missing image
    decoded.entry(identifier).or_insert_with(|| options.decode_resource(&space.resource_key(resource))).as_ref()
}
