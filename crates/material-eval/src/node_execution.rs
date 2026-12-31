use crate::{Cache, Cooked, NodeOutput, NodeResult, Options, identifier, now_ms};
use crate::{
    cache_key::{hash_of, image_key, variable_key},
    graph_instance::cook_instance,
    parameter::{ResolvedParameters, inspection_parameters, resolve_parameters},
    prepared_graph::PreparedGraph,
    value_execution::evaluate_value,
};
use craft_texture::{Image, Kind};
use materialcraft_core::{Node, OutputFormat, Package, Value};
use materialcraft_nodes::{
    CookContext,
    atomic::{ComputedImage, MaterialImage, MaterialInput, MaterialPass},
    find,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

mod bound_variables;
mod wired_input;
pub(crate) use bound_variables::BoundVariables;
use wired_input::WiredInput;

/// The magenta image a failed node shows
pub fn error_image(w: u32, h: u32) -> Image {
    Image::filled(w, h, Kind::Color, [1.0, 0.0, 1.0, 1.0])
}

pub(crate) async fn cook_node<'a>(
    package: &'a Package,
    graph_index: usize,
    calls: &crate::graph_calls::GraphCalls<'a>,
    prepared: &PreparedGraph<'_>,
    node: &'a Node,
    cooked: &Cooked,
    reuse: &crate::cook_reuse::CookReuse,
    graph_variables: &BTreeMap<String, Value>,
    options: &Options<'a>,
    input_image: Option<&Image>,
    cache: &Mutex<Cache>,
    previous: Option<&'a crate::PreviewSampling>,
    sampling: &mut crate::PreviewSampling,
) -> NodeResult {
    let (input_ports, output_ports) = prepared.ports(node.id);
    let definition = find(&node.def);

    // Gather inputs by port order, with their keys
    let mut sources = Vec::new();
    let mut input_formats = Vec::new();
    let mut image_outputs = Vec::new();
    let mut resident_values = BTreeMap::new();
    let mut incoming = Vec::new();
    let mut input_keys = Vec::new();
    let mut base_level_only = [false; materialcraft_nodes::MAX_IMAGE_INPUTS + 1];
    let mut background_source = None;
    let mut variables = std::borrow::Cow::Borrowed(graph_variables);
    let mut fixed = std::borrow::Cow::Borrowed(options.literal_inputs.as_slice());
    let mut input_error = None;
    let defer_values = !node.disabled
        && matches!(node.def.as_str(), "value_processor" | "pixel_processor")
        && options.blur_executor.is_some()
        && node.bindings.is_empty()
        && node.functions.is_empty()
        && node.base.functions.is_empty();
    for port in input_ports {
        let connection = prepared.image_edge(node.id, &port.id);
        let source = connection.and_then(|connection| {
            let result = cooked.nodes.get(&connection.from)?;
            let index = prepared.ports(connection.from).1.iter().position(|output| output.id == connection.from_port)?;
            Some((result.outputs.get(index)?, result.key ^ hash_of(&index), result.output_base(index)?))
        });
        input_keys.push(source.as_ref().map_or(0, |(_, key, base)| {
            // Instance ports can inherit their displayed extent from any of the caller's inputs
            if node.def == "graph_instance" { hash_of(&(key, base.scales_with_parent.then_some(base.parent_extent))) } else { *key }
        }));
        let output = source.map(|source| source.0);

        if let Some(expected) = port.value_type {
            let value = match output.as_ref() {
                Some(NodeOutput::DeviceValue(value)) if defer_values && value.kind == expected && !port.id.starts_with('$') => {
                    resident_values.insert(port.id.as_str(), value);
                    expected.default_value()
                }
                Some(output) => {
                    let value = output.as_value();
                    if let NodeOutput::DeviceValue(device) = output {
                        record_readback(device.take_readback_bytes(), options);
                    }
                    if let Some(value) = value.filter(|value| materialcraft_core::ValueType::of(value) == Some(expected)) {
                        value.clone()
                    } else {
                        input_error = Some(format!("input '{}' requires {}", port.id, expected.label()));
                        expected.default_value()
                    }
                }
                None => expected.default_value(),
            };

            variables.to_mut().insert(port.id.clone(), value);
            if fixed.contains(&port.id) {
                fixed.to_mut().retain(|name| name != &port.id);
            }
        } else {
            if output.as_ref().is_some_and(|output| output.is_value()) && !matches!(node.def.as_str(), "output" | "dot") {
                input_error = Some(format!("input `{}` requires an image", port.id));
            }

            let wired = if options.depth != 0 && matches!(node.def.as_str(), "pixel_processor" | "value_processor" | "fx_map" | "blur" | "directional_blur") {
                connection.and_then(|edge| prepared.index.node(edge.from)).and_then(|bridge| wired_texture(options, bridge))
            } else {
                None
            };
            if node.def == "fx_map"
                && let Some(level) = base_level_only.get_mut(sources.len())
            {
                *level = wired.as_ref().map_or(matches!(output, Some(NodeOutput::BaseLevel(_))), |input| input.base_level);
                if port.id == "background" {
                    background_source = if wired.is_some() {
                        connection.and_then(|edge| prepared.index.node(edge.from)).and_then(|bridge| options.input_bases.get(&identifier(bridge))).copied()
                    } else {
                        source.map(|(_, _, base)| base)
                    };
                }
            }
            let stored = source.and_then(|(output, _, base)| output.material_input(base.format));
            let image = wired.as_ref().map(|input| (input.image, input.format)).or(stored);
            sources.push(image.map(|(input, _)| input));
            image_outputs.push(wired.as_ref().and_then(|input| input.device_output).or(output));
            input_formats.push(image.map_or(OutputFormat::F32, |(_, format)| format));
        }

        incoming.push(source.map(|(output, _, base)| (output, base)));
    }

    // Named value sockets precede catalog inputs. Instances keep the full declared argument order
    let offset = if node.def == "graph_instance" { 0 } else { input_ports.len() - sources.len() };
    let catalog_inputs = &incoming[offset..];
    let catalog_ports = &input_ports[offset..];
    let input_base = prepared.input_base(node.id, cooked).or_else(|| {
        if !matches!(node.def.as_str(), "input_color" | "input_grayscale") {
            return None;
        }

        let source = options.input_bases.get(&identifier(node))?;

        // This wire controls the size but the bridge sets its own storage precision
        Some(crate::ResolvedBaseParameters {
            size: source.size,
            size_underflow: source.size_underflow,
            scales_with_parent: source.scales_with_parent,
            parent_extent: source.parent_extent,
            dynamic_size: source.dynamic_size,
            bound_size: source.bound_size,
            pixel_size: source.pixel_size,
            pixel_ratio: source.pixel_ratio,
            tiling: source.tiling,
            bound_image: source.bound_image,
            ..prepared.parent_base
        })
    });
    let mut assigned_integers = Vec::new();
    let mut pattern_writes = (node.def == "fx_map").then_some(&mut assigned_integers);
    let (mut base, base_values, base_error) =
        match crate::resolved_base_parameters::evaluate(&node.base, input_base, prepared.parent_base, &mut variables, &fixed, pattern_writes.as_deref_mut()) {
            Ok((base, values)) => (base, values, None),
            Err(error) => (crate::ResolvedBaseParameters::resolve(&node.base, input_base, prepared.parent_base), BTreeMap::new(), Some(error)),
        };

    if node.disabled
        && let Some(input) = input_base
    {
        base = input;
    }

    let (w, h) = crate::node_size::cook_size(base.size, node, &prepared.index, options);
    let cancelled = || options.cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed));
    let fail = |message: String, key: u64| NodeResult {
        base,
        base_values: base_values.clone(),
        parameters: BTreeMap::new(),
        outputs: if cancelled() { Arc::default() } else { Arc::new(vec![NodeOutput::Image(error_image(w, h)); output_ports.len().max(1)]) },
        output_bases: None,
        error: Some(message),
        ms: 0.0,
        key,
        cached: false,
        gpu: None,
    };

    if let Some(error) = prepared.base_error.as_ref().map(|(_, message)| message).or(base_error.as_ref()) {
        return fail(error.clone(), 0);
    }

    if let Some(error) = input_error {
        return fail(error, 0);
    }

    if !node.functions.is_empty()
        || matches!(
            node.def.as_str(),
            "pixel_processor"
                | "value_processor"
                | "fx_map"
                | "transformation"
                | "blend"
                | "levels"
                | "blur"
                | "directional_blur"
                | "directional_warp"
                | "warp"
                | "sharpen"
                | "distance"
                | "emboss"
        )
    {
        base.variables(variables.to_mut());
    }

    let seed = base.seed;

    // Preserve inspection, switch probes and mip forwarding
    let deferred_properties: &[&str] = if !node.disabled
        && options.depth != 0
        && !node.functions.is_empty()
        && options.blur_executor.is_some()
        && matches!(base.format, OutputFormat::Inherit | OutputFormat::U8 | OutputFormat::U16)
        && !(prepared.probed_switches && crate::switch_plan::switch(node))
        && !image_outputs.iter().any(|output| matches!(output, Some(NodeOutput::BaseLevel(_))))
    {
        let same_size = sources.iter().flatten().all(|source| source.size() == [w, h]);
        match node.def.as_str() {
            "blend" if !same_size || node.functions.len() != 1 => &[],
            "warp" if !same_size => &[],
            definition => MaterialPass::function_parameters(definition),
        }
    } else {
        &[]
    };
    let ResolvedParameters { values: mut parameters, instance_literals, dynamic_blend_opacity, gpu_functions, bound_image_property } =
        match resolve_parameters(package, node, definition, &mut variables, base, &fixed, pattern_writes, deferred_properties) {
            Ok(parameters) => parameters,
            Err(error) => return fail(error, 0),
        };

    let bound_image = if node.disabled {
        base.bound_image
    } else {
        base.bound_size
            || bound_image_property
            || dynamic_blend_opacity
            || (node.def == "fx_map" && base.bound_seed)
            || input_base.is_some_and(|source| source.bound_image)
            || prepared.inactive.get(&node.id).is_some_and(|(_, source)| source.bound_image)
            || incoming.iter().flatten().any(|(_, source)| source.bound_image)
    };
    let base = crate::ResolvedBaseParameters { bound_image, ..base };
    let background_tiling = background_source.filter(|source| source.dynamic_size == base.dynamic_size).map(|source| source.tiling);
    if matches!(node.def.as_str(), "blur" | "emboss") {
        variables.to_mut().insert("$pixelsize".into(), Value::Float2(base.pixel_size));
    }
    let variables = &variables;
    let bindings = BoundVariables { values: variables, fixed: &fixed, assigned_integers: &assigned_integers };

    let tile = base.tiling[0] && base.tiling[1];

    let input_name = identifier(node);
    let device_input = match node.def.as_str() {
        "input_color" | "input_grayscale" if !node.disabled => options.device_inputs.get(&input_name).and_then(|(output, key)| {
            let NodeOutput::Device(image) = output else { return None };
            let format = *options.input_formats.get(&input_name)?;
            Some((image, *key, format))
        }),
        _ => None,
    };
    let direct_device_input = device_input.filter(|(image, _, format)| {
        let kind = if node.def == "input_grayscale" { Kind::Gray } else { Kind::Color };
        image.kind == kind && image.size == [w, h] && *format == base.format && image.format == base.format
    });

    // Reuse the graph's decoded input while retaining its storage and binding metadata
    let input_image = input_image.map(|image| {
        let name = identifier(node);
        if options.inputs.contains_key(&name) {
            let format = options.input_formats.get(&name).copied();
            return (image.clone(), format, options.bitmap_formats.get(&name).copied(), options.base_level_inputs.contains(&name));
        }

        let bitmap = if image.integer_sampling() {
            package
                .graphs
                .get(graph_index)
                .and_then(|graph| graph.input_images.get(&name))
                .and_then(|binding| package.resource(binding))
                .and_then(|resource| materialcraft_core::png_sample_format(resource.bytes.as_slice()))
        } else {
            None
        };
        (image.clone(), None, bitmap, false)
    });

    // Reuse the upstream port key to avoid downloading pixels for hashing
    let wired = options.depth != 0 && (device_input.is_some() || input_image.as_ref().is_some_and(|(_, upstream, _, _)| upstream.is_some()));
    let resource_hash = match parameters.get(crate::cache_key::resource_parameter(node)) {
        Some(Value::Text(name)) => package.resource(name).map_or(0, |r| r.bytes.content_hash()),
        _ => 0,
    };

    let registry = options.registry.unwrap_or(package);
    let (variables_key, uses_random) = variable_key(node, &parameters, &bindings);
    let mut independent = crate::cache_key::seed_independent(&node.def) || matches!(node.def.as_str(), "pixel_processor" | "value_processor") && !uses_random;
    let mut static_instance = false;
    let subgraph_hash = if node.def == "graph_instance" {
        crate::graph_instance::resolve(registry, package, node).map_or(0, |(source, index, _)| {
            // SBS call sites can expose different names, types and orders for the same source
            let interface = node.instance.as_ref().map(|instance| (&instance.inputs, &instance.outputs));
            let mut digests = calls.digests.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let digest = digests.get_cached(registry, source, index, Some(cache));
            static_instance = digests.independent_of_context(registry, source, index);
            independent = static_instance || source.graphs[index].seed_mode == materialcraft_core::ParameterInheritance::Absolute;
            hash_of(&(digest, interface))
        })
    } else {
        0
    };

    let keep_device_output = node.def == "dot" || options.depth != 0 || options.keep_device_outputs;
    let mut key = hash_of(&(
        &node.def,
        serde_json::to_string(&parameters).unwrap_or_default(),
        (dynamic_blend_opacity, bound_image, background_tiling),
        (
            w,
            h,
            (!independent).then_some(seed),
            tile,
            node.disabled,
            base.size,
            base.size_underflow,
            // Other nodes cache only pixels and resolve their display properties again on a hit
            (
                base.dynamic_size,
                base.bound_size,
                matches!(node.def.as_str(), "graph_instance" | "fx_map" | "pixel_processor").then_some(base.scales_with_parent.then_some(base.parent_extent)),
            ),
            base.format,
            base.tiling,
            base.pixel_ratio,
            base.pixel_size.map(f32::to_bits),
        ),
        &input_keys,
        resource_hash,
        subgraph_hash,
        // Child outputs can exceed the instance size, so their cap is independent of w/h
        (node.def == "graph_instance").then(|| {
            let env = options.environment;
            (options.max_size, options.preserve_preview_lookups, (!static_instance).then_some((env.time_seconds.to_bits(), env.uv_tile, env.normal_format)))
        }),
        (node.def == "output").then_some(keep_device_output),
        device_input.map(|(image, key, format)| (key, format, image.size, image.kind, image.format, wired)),
        input_image.as_ref().map(|(image, upstream, bitmap, base_level)| (image_key(image, cache), upstream, bitmap, wired, base_level)),
        (variables_key, &instance_literals),
    ));
    for (name, (shader, _)) in &gpu_functions {
        let inputs = shader.uniforms.iter().map(|value| value.map(f32::to_bits)).collect::<Vec<_>>();
        key = hash_of(&(key, name, &shader.source, shader.kind as u32, shader.fixed_uniform_color, inputs));
    }

    if options.previous_sampling.is_some() && (input_image.is_some() || device_input.is_some() && direct_device_input.is_none()) {
        let name = identifier(node);
        if let Some(&upstream) = options.preview_input_keys.get(&name) {
            key = hash_of(&(key, upstream));
        } else if let Some(graph) = package.graphs.get(graph_index)
            && let Some(binding) = graph.input_images.get(&name)
        {
            key = hash_of(&(key, binding, graph.input_images_linear.contains(&name), graph.input_images_from_file.contains(&name)));
        }
    }
    let instance_input_key = key;
    if options.previous_sampling.is_some() && !node.disabled {
        if node.def == "graph_instance" {
            key = sampling.reuse_instance(previous, node.id, key);
        } else if node.def == "fx_map" && base_level_only.contains(&true) {
            key = sampling.stamp(previous, node.id, key, &input_keys[offset..], &mut base_level_only);
        }
    }
    let (hit, _pending) = reuse.lookup(key, cache);
    if let Some(mut outputs) = hit {
        // The caller owns the seed on every port even when a child's pixels are invariant
        if independent
            && let Some(bases) = &mut outputs.bases
            && bases.iter().any(|port| port.seed != seed)
        {
            for port in Arc::make_mut(bases) {
                port.seed = seed;
            }
        }
        inspection_parameters(node, &mut parameters);
        let base = outputs.bases.as_deref().and_then(|ports| ports.first()).copied().unwrap_or(base);
        return NodeResult {
            base,
            base_values,
            parameters,
            outputs: outputs.values,
            output_bases: outputs.bases,
            error: None,
            ms: 0.0,
            key,
            cached: true,
            gpu: None,
        };
    }

    let started_ms = now_ms();

    // SVG uses one decoded resource across dispatch, refusal and late readback recovery
    let svg = std::sync::OnceLock::new();
    let resource = |name: &str| {
        if node.def == "svg" { svg.get_or_init(|| options.decode_resource(name)).clone() } else { options.decode_resource(name) }
    };

    // Preserve connected planes and sampling metadata without an extra dispatch
    let default_image = match node.def.as_str() {
        "input_color" | "input_grayscale" => device_input.is_none() && input_image.is_none(),
        "output" | "dot" => keep_device_output && catalog_inputs.first().is_none_or(Option::is_none),
        _ => false,
    };
    if !node.disabled
        && (default_image
            || matches!(
                node.def.as_str(),
                "blend"
                    | "svg"
                    | "emboss"
                    | "text"
                    | "transformation"
                    | "gradient_map"
                    | "curve"
                    | "distance"
                    | "gradient_dynamic"
                    | "normal"
                    | "blur"
                    | "directional_blur"
                    | "directional_warp"
                    | "warp"
                    | "levels"
                    | "uniform"
                    | "grayscale_conversion"
                    | "channels_shuffle"
                    | "sharpen"
                    | "hsl"
            ))
        && let Some(executor) = options.blur_executor
        && let Some(definition) = definition
    {
        let context = CookContext {
            input_formats: &input_formats,
            format: base.format,
            w,
            h,
            seed,
            tile,
            inputs: &[],
            params: &parameters,
            resource: &resource,
            vars: &bindings,
        };

        // A selected host texture can carry a restricted mip chain through an unchanged Blend
        let preserve_levels = node.def == "blend"
            && !dynamic_blend_opacity
            && materialcraft_nodes::atomic::blend_crop(&parameters).is_none()
            && sources.get(2).is_none_or(Option::is_none)
            && image_outputs.iter().take(2).any(|output| matches!(output, Some(NodeOutput::BaseLevel(_))))
            && (context.f("opacity") <= 0.0 || context.f("opacity") >= 1.0 && matches!(context.i("mode"), 0 | 7));
        let mut fallback_programs = BTreeMap::new();
        let mut result = if !gpu_functions.is_empty() {
            let mut shaders = BTreeMap::new();
            for (name, (shader, program)) in gpu_functions {
                shaders.insert(name.clone(), shader);
                fallback_programs.insert(name, program);
            }
            MaterialPass::with_functions(&node.def, &context, &sources, shaders, executor, options.cancel)
        } else if preserve_levels {
            None
        } else {
            MaterialPass::execute(&node.def, &context, &sources, executor, options.cancel)
        };

        // A refused dispatch can still use the ordinary filter on resident inputs
        if result.is_none() && !cancelled() && !fallback_programs.is_empty() {
            let mut restored = parameters.clone();
            for (name, program) in std::mem::take(&mut fallback_programs) {
                if let Err(error) = crate::parameter_function::restore_scalar(definition, &name, &program, variables, base.size, &mut restored) {
                    return fail(format!("function of `{name}`: {error}"), key);
                }
            }

            let context = CookContext { params: &restored, ..context };
            result = MaterialPass::execute(&node.def, &context, &sources, executor, options.cancel);
            parameters = restored;
        }

        if let Some((kind, plane, execution)) = result {
            if let Some(work) = options.device_work {
                work.lock().unwrap_or_else(std::sync::PoisonError::into_inner).record(&node.def, &execution);
            }
            if let Some(count) = options.gpu_progress {
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let fallback_inputs: Vec<_> = sources
                .iter()
                .filter(|_| executor.retain_host_fallback())
                .map(|input| match input {
                    Some(MaterialInput::Host(image)) => Some(NodeOutput::Image((*image).clone())),
                    Some(MaterialInput::Device(image)) => Some(NodeOutput::Device(image.retry_input())),
                    None => None,
                })
                .collect();
            let mut fallback_parameters = parameters.clone();
            let foreground = svg.get().cloned().flatten();
            let blank_bridge = default_image && matches!(node.def.as_str(), "dot" | "output");
            let opacity_can_change = dynamic_blend_opacity && node.def == "blend";
            let format = base.format;
            let mut fallback_variables: BTreeMap<String, Value> =
                ["$pixelsize", "$pixelratio", "$tiling"].into_iter().filter_map(|name| variables.get(name).map(|value| (name.into(), value.clone()))).collect();

            // Keep each deferred program's getters for a late readback retry
            for graph in fallback_programs.keys().filter(|_| executor.retain_host_fallback()).filter_map(|name| node.functions.get(name)) {
                let getters = graph.nodes.iter().filter_map(|op| match &op.value {
                    Some(Value::Text(name)) if op.op.starts_with("get_") => Some(name.strip_prefix('%').unwrap_or(name)),
                    None if op.op.starts_with("get_") => Some(""),
                    _ => None,
                });
                fallback_variables
                    .extend(getters.chain(["$sizelog2", "$randomseed"]).filter_map(|name| variables.get_key_value(name).map(|(k, v)| (k.clone(), v.clone()))));
            }
            let image = MaterialImage::from_compute(options.blur_executor, [w, h], kind, format, plane, move || {
                for (name, program) in fallback_programs {
                    crate::parameter_function::restore_scalar(definition, &name, &program, &fallback_variables, base.size, &mut fallback_parameters).ok()?;
                }

                let images = fallback_inputs
                    .iter()
                    .map(|slot| match slot {
                        Some(source) => Some(Some(source.as_image()?.clone())),
                        None => Some(None),
                    })
                    .collect::<Option<Vec<_>>>()?;
                let context = CookContext {
                    input_formats: &input_formats,
                    format,
                    w,
                    h,
                    seed,
                    tile,
                    inputs: &images,
                    params: &fallback_parameters,
                    resource: &|_| foreground.clone(),
                    vars: &fallback_variables,
                };
                let result = if opacity_can_change { materialcraft_nodes::atomic::blend_with_opacity(&context, true) } else { (definition.cook)(&context) };
                result.ok()?.into_iter().next().map(|image| if blank_bridge { image } else { crate::output_precision::apply(image, format) })
            });
            let image = if blank_bridge { image.unstored_bridge() } else { image };
            inspection_parameters(node, &mut parameters);
            let result = NodeResult {
                base,
                base_values,
                parameters,
                outputs: Arc::new(vec![NodeOutput::Device(Arc::new(image))]),
                output_bases: None,
                error: None,
                ms: (now_ms() - started_ms) as f32,
                key,
                cached: false,
                gpu: Some(Arc::new(execution)),
            };
            reuse.record(&result);
            return result;
        }
    }
    if cancelled() {
        return fail("cook cancelled".into(), key);
    }

    if matches!(node.def.as_str(), "dot" | "output")
        && let Some(Some((NodeOutput::Device(source), _))) = catalog_inputs.first()
        && source.size == [w, h]
    {
        let image = if keep_device_output {
            NodeOutput::Device(source.clone())
        } else if let Some(image) = materialize(source, options) {
            NodeOutput::Image(image.clone())
        } else {
            return fail("material output could not be read".into(), key);
        };

        inspection_parameters(node, &mut parameters);
        let result = NodeResult {
            base,
            base_values,
            parameters,
            outputs: Arc::new(vec![image]),
            output_bases: None,
            error: None,
            ms: (now_ms() - started_ms) as f32,
            key,
            cached: false,
            gpu: None,
        };
        reuse.record(&result);
        return result;
    }

    if !node.disabled
        && matches!(node.def.as_str(), "value_processor" | "pixel_processor")
        && let Some((output, execution, reads_parameter)) = crate::gpu_function_execution::cook_gpu_function(
            node.def == "value_processor",
            &parameters,
            &bindings,
            &resident_values,
            &sources,
            &input_formats,
            [w, h],
            base,
            options,
        )
    {
        if let Some(work) = options.device_work {
            work.lock().unwrap_or_else(std::sync::PoisonError::into_inner).record(&node.def, &execution);
        }
        if let Some(count) = options.gpu_progress {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        inspection_parameters(node, &mut parameters);
        let result = NodeResult {
            base,
            base_values,
            parameters,
            outputs: Arc::new(vec![output]),
            output_bases: (reads_parameter && !base.bound_image).then_some(Arc::from([crate::ResolvedBaseParameters { bound_image: true, ..base }])),
            error: None,
            ms: (now_ms() - started_ms) as f32,
            key,
            cached: false,
            gpu: Some(Arc::new(execution)),
        };
        reuse.record(&result);
        return result;
    }

    if cancelled() {
        return fail("cook cancelled".into(), key);
    }

    let mut host_variables;
    let bindings = if resident_values.is_empty() {
        bindings
    } else {
        host_variables = bindings.values.clone();
        for (name, device) in resident_values {
            let value = device.host();
            record_readback(device.take_readback_bytes(), options);
            let Some(value) = value else { return fail(format!("input {name} could not be read"), key) };
            host_variables.insert(name.to_owned(), value.clone());
        }
        BoundVariables { values: &host_variables, ..bindings }
    };
    let value = if node.def == "value_processor" && !node.disabled {
        let sample = |reads: &[u8], index: usize, uv, bilinear, repeat| {
            if options.cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) {
                return Err("material evaluation cancelled".into());
            }

            let Some(source) = sources.get(index).copied().flatten() else { return Ok(None) };
            let format = input_formats[index];
            let host = match source {
                MaterialInput::Host(image) => image,
                MaterialInput::Device(image) => {
                    // Share one host image across repeated samples to avoid per-instruction waits
                    if reads.get(index) == Some(&1)
                        && !sources.iter().zip(reads).enumerate().any(|(slot, (source, &count))| {
                            slot != index && count != 0 && matches!(source, Some(MaterialInput::Device(other)) if Arc::ptr_eq(&image.plane, &other.plane))
                        })
                        && let Some((pixel, bytes)) = image.sample_uniform(uv, format, bilinear, repeat, options.cancel)
                    {
                        record_readback(bytes, options);
                        return Ok(Some((pixel, image.kind)));
                    }

                    if options.cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) {
                        return Err("material evaluation cancelled".into());
                    }

                    materialize(image, options).ok_or("material input could not be read")?
                }
            };
            Ok(Some((materialcraft_nodes::sample_uniform(host, uv, format, bilinear, repeat), host.kind())))
        };
        Some(evaluate_value(&parameters, &bindings, seed, [w, h], sample, tile))
    } else {
        None
    };
    let image_sources = if value.is_some() || node.def == "graph_instance" { &[][..] } else { &sources };
    let store_pattern_background = node.def == "fx_map"
        && base.format == OutputFormat::F16
        && input_formats.first().is_some_and(|format| matches!(format, OutputFormat::Inherit | OutputFormat::U8 | OutputFormat::U16))
        && sources.first().copied().flatten().is_some_and(|source| source.size() == [w, h])
        && catalog_ports
            .first()
            .is_some_and(|port| prepared.source_base(node.id, &port.id, cooked).is_some_and(|source| source.dynamic_size != base.dynamic_size));

    // Sample the original FX-Map input even when other consumers use a resized copy
    let pattern_inputs: Vec<_> = image_outputs
        .iter()
        .zip(&sources)
        .enumerate()
        .map(|(index, input)| match input {
            (Some(NodeOutput::Device(image)), Some(MaterialInput::Device(_)))
                if node.def == "fx_map" && options.blur_executor.is_some() && !(index == 0 && store_pattern_background) =>
            {
                Some(Arc::clone(image))
            }
            _ => None,
        })
        .collect();
    let deferred = |index| pattern_inputs.get(index).is_some_and(Option::is_some);
    let mut inputs: Vec<_> = image_sources
        .iter()
        .copied()
        .enumerate()
        .map(|(index, image)| match image {
            Some(MaterialInput::Host(image)) => Some(image.clone()),
            Some(MaterialInput::Device(image)) if !node.disabled && !deferred(index) => materialize(image, options).cloned(),
            _ => None,
        })
        .collect();
    if !node.disabled && image_sources.iter().zip(&inputs).enumerate().any(|(index, (source, host))| !deferred(index) && source.is_some() && host.is_none()) {
        return fail("material input could not be read".into(), key);
    }

    let mut output_bases: Option<Arc<[_]>> = None;
    let mut gpu = None;
    let result: Result<Vec<NodeOutput>, String> = if node.disabled {
        let input = if let Some(primary) = prepared.primary_input(node.id) {
            input_ports.iter().position(|port| port.id == primary).and_then(|index| incoming.get(index)).copied().flatten()
        } else {
            incoming.iter().zip(input_ports).find_map(|(output, port)| if node.input_values.contains_key(&port.id) { None } else { *output })
        };
        let output = input.map(|(output, _)| output.clone()).unwrap_or_else(|| NodeOutput::Image(Image::filled(w, h, Kind::Gray, [0.0; 4])));
        Ok(vec![output; output_ports.len().max(1)])
    } else if node.def == "input_value" {
        let value = variables.get(&identifier(node)).or_else(|| parameters.get("default")).cloned().unwrap_or(Value::Float(0.0));
        Ok(vec![NodeOutput::Value(value)])
    } else if let Some(value) = value {
        value.map(|value| vec![NodeOutput::Value(value)])
    } else if matches!(node.def.as_str(), "output" | "dot")
        && let Some(Some((output, _))) = catalog_inputs.first()
        && (output.is_value()
            || matches!(output, NodeOutput::BaseLevel(stored) | NodeOutput::BoundBitmap { stored, .. } if (stored.width(), stored.height()) == (w, h)))
    {
        Ok(vec![(*output).clone()])
    } else if let Some((source, _, _)) = direct_device_input {
        Ok(vec![NodeOutput::Device(Arc::clone(source))])
    } else if let Some((source, _, format)) = device_input {
        let kind = if node.def == "input_grayscale" { Kind::Gray } else { Kind::Color };
        if wired
            && source.kind == kind
            && source.format == format
            && let Some(executor) = options.blur_executor
            && let Some((plane, execution)) = MaterialPass::resize_connected(source, [w, h], base.format, base.tiling, executor, options.cancel)
        {
            if let Some(work) = options.device_work {
                work.lock().unwrap_or_else(std::sync::PoisonError::into_inner).record(&node.def, &execution);
            }
            if let Some(count) = options.gpu_progress {
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            gpu = Some(Arc::new(execution));
            let original = source.retry_input();
            let image = MaterialImage::from_compute(options.blur_executor, [w, h], kind, base.format, plane, move || {
                Some(materialcraft_nodes::resize_connected_image(original.host()?.clone(), (w, h), kind, format, base.format, base.tiling))
            });
            Ok(vec![NodeOutput::Device(Arc::new(image))])
        } else if let Some(host) = materialize(source, options) {
            let image = if wired {
                materialcraft_nodes::resize_connected_image(host.clone(), (w, h), kind, format, base.format, base.tiling)
            } else {
                materialcraft_nodes::resize_bound_image(host.clone(), (w, h), kind, format, base.format, [false; 2])
            };
            Ok(vec![NodeOutput::Image(image)])
        } else {
            Err("material input could not be read".into())
        }
    } else if let Some((image, upstream, bitmap, inherited_base_level)) = input_image {
        let kind = if node.def == "input_grayscale" { Kind::Gray } else { Kind::Color };
        let format = upstream.unwrap_or(OutputFormat::F32);
        let source = bitmap.unwrap_or(format);
        let external = if wired { None } else { crate::external_image::resize(&image, (w, h), kind, source, base.format) };
        let tiling = if wired { base.tiling } else { [false; 2] };
        let output = external.unwrap_or_else(|| {
            let base_level = if wired {
                inherited_base_level && image.kind() == kind && (image.width(), image.height()) == (w, h) && format == base.format
            } else {
                crate::external_image::base_level_only(&image, (w, h), kind, source, base.format)
            };
            let resize = if wired { materialcraft_nodes::resize_connected_image } else { materialcraft_nodes::resize_bound_image };
            let image = resize(image, (w, h), kind, format, base.format, tiling);
            if base_level { NodeOutput::BaseLevel(image) } else { NodeOutput::Image(image) }
        });
        Ok(vec![output])
    } else if node.def == materialcraft_core::MISSING_NODE {
        let name = if node.label.is_empty() { "this node" } else { node.label.as_str() };

        Err(format!("unsupported node `{name}`"))
    } else if node.def == "graph_instance" {
        cook_instance(
            package,
            calls,
            node,
            input_ports,
            output_ports,
            &incoming,
            &input_keys,
            &parameters,
            &instance_literals,
            base,
            options,
            previous.and_then(|p| p.child(node.id)),
        )
        .await
        .map(|instance| {
            if let Some((child, outputs)) = instance.sampling {
                key = hash_of(&(instance_input_key, outputs));
                sampling.record_instance(node.id, instance_input_key, key, child);
            }
            let (values, bases): (Vec<_>, Vec<_>) = instance.ports.into_iter().unzip();
            output_bases = Some(bases.into());
            values
        })
    } else if let Some(definition) = definition {
        if let (Some(tiling), Some(Some(image)), Some(&source)) = (background_tiling, inputs.first_mut(), input_formats.first())
            && let Some(filtered) = materialcraft_nodes::pattern::direct_background_sample(image, (w, h), source, tiling)
        {
            *image = filtered;
        }
        let store_inputs = match base.format {
            OutputFormat::F16 => matches!(node.def.as_str(), "blend" | "fx_map" | "levels" | "sharpen" | "blur"),
            OutputFormat::F32 => node.def == "blur",
            _ => false,
        };
        if store_inputs {
            // Normalize sized inputs at working precision but preserve pattern sampling precision
            for ((image, format), port) in inputs.iter_mut().zip(&mut input_formats).zip(catalog_ports) {
                if (node.def != "fx_map" || port.id == "background")
                    && matches!(format, OutputFormat::U8 | OutputFormat::U16 | OutputFormat::Inherit)
                    && let Some(image) = image
                    && (image.width(), image.height()) == (w, h)
                    && prepared.source_base(node.id, &port.id, cooked).is_some_and(|source| source.dynamic_size != base.dynamic_size)
                {
                    *image = crate::output_precision::apply(image.clone(), base.format);
                    if node.def == "blur" {
                        // Fractional blur taps use the working texture's sampler
                        *format = base.format;
                    }
                }
            }
        }
        let context = CookContext {
            input_formats: &input_formats,
            format: base.format,
            w,
            h,
            seed,
            tile,
            inputs: &inputs,
            params: &parameters,
            resource: &resource,
            vars: &bindings,
        };
        let proceed = || async {
            calls.checkpoint().await;
            !cancelled()
        };
        if node.def == "bitmap" {
            crate::external_image::bitmap(&context, package, options.blur_executor, options.cancel).map(|(output, execution)| {
                if let Some(execution) = execution {
                    if let Some(work) = options.device_work {
                        work.lock().unwrap_or_else(std::sync::PoisonError::into_inner).record(&node.def, &execution);
                    }
                    if let Some(count) = options.gpu_progress {
                        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    gpu = Some(Arc::new(execution));
                }
                vec![output]
            })
        } else if matches!(node.def.as_str(), "fx_map" | "pixel_processor") {
            let pattern = node.def == "fx_map";
            let drawing = if pattern {
                materialcraft_nodes::pattern::cook_with_material_inputs(
                    &context,
                    &base_level_only,
                    bound_image,
                    base.format,
                    &pattern_inputs.iter().map(Option::as_deref).collect::<Vec<_>>(),
                    options.blur_executor,
                    options.cancel,
                )
            } else if calls.sliced() && options.blur_executor.is_none() {
                materialcraft_nodes::function::pixel_processor_sliced(&context, proceed).await.map(|(image, bound)| (ComputedImage::Host(image), bound, None))
            } else {
                materialcraft_nodes::function::pixel_processor_with_executor(&context, options.blur_executor, options.cancel)
            };
            for input in pattern_inputs.iter().flatten() {
                record_readback(input.take_download_bytes(), options);
            }
            drawing.map(|(image, reads_input, execution)| {
                if let Some(execution) = execution {
                    if let Some(work) = options.device_work {
                        work.lock().unwrap_or_else(std::sync::PoisonError::into_inner).record(&node.def, &execution);
                    }
                    if let Some(count) = options.gpu_progress {
                        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    gpu = Some(Arc::new(execution));
                }

                // Cache the drawing program's dependency on graph inputs alongside its pixels
                if reads_input && !bound_image {
                    output_bases = Some(Arc::from([crate::ResolvedBaseParameters { bound_image: true, ..base }]));
                }
                let output = match image {
                    ComputedImage::Host(image) => NodeOutput::Image(crate::output_precision::apply(image, base.format)),
                    ComputedImage::Device(plane) => {
                        let kind = if pattern && parameters.get("color_mode").and_then(Value::as_bool).unwrap_or(false) { Kind::Color } else { Kind::Gray };
                        let parameters = parameters.clone();
                        let variables = bindings.values.clone();
                        let fixed = bindings.fixed.to_vec();
                        let assigned_integers = bindings.assigned_integers.to_vec();
                        let device_only = pattern && options.blur_executor.is_some_and(|executor| executor.require_fx_map_gpu());
                        let pattern_inputs: Vec<_> =
                            pattern_inputs.iter().filter(|_| !device_only).map(|input| input.as_ref().map(|image| image.retry_input())).collect();
                        let image = MaterialImage::from_compute(options.blur_executor, [w, h], kind, base.format, plane, move || {
                            if device_only {
                                return None;
                            }

                            let bindings = BoundVariables { values: &variables, fixed: &fixed, assigned_integers: &assigned_integers };
                            let context = CookContext {
                                input_formats: &input_formats,
                                format: base.format,
                                w,
                                h,
                                seed,
                                tile,
                                inputs: &inputs,
                                params: &parameters,
                                resource: &|_| None,
                                vars: &bindings,
                            };
                            let result = if pattern {
                                materialcraft_nodes::pattern::cook_with_material_inputs(
                                    &context,
                                    &base_level_only,
                                    bound_image,
                                    base.format,
                                    &pattern_inputs.iter().map(Option::as_deref).collect::<Vec<_>>(),
                                    None,
                                    None,
                                )
                                .and_then(|(image, bound, _)| Ok((image.into_host().ok_or("pattern rasterizer returned no host image")?, bound)))
                            } else {
                                materialcraft_nodes::function::pixel_processor_with_dependencies(&context)
                            };
                            result.ok().map(|(image, _)| crate::output_precision::apply(image, base.format))
                        });
                        NodeOutput::Device(Arc::new(image))
                    }
                };
                vec![output]
            })
        } else {
            let sliced_warp = node.def == "directional_warp" && calls.sliced() && options.blur_executor.is_none();
            let result = if sliced_warp {
                materialcraft_nodes::atomic::directional_warp_sliced(&context, proceed).await
            } else if node.def == "text"
                && !context.text("fontdata").is_empty()
                && context.text("fontdata") != materialcraft_nodes::atomic::BUILTIN_STROKE_FONT
                && let Some(font) = package.resource(context.text("fontdata"))
            {
                materialcraft_nodes::atomic::text_with_font(&context, font.bytes.as_slice())
            } else if matches!(node.def.as_str(), "blur" | "directional_blur" | "directional_warp")
                && let Some(executor) = options.blur_executor
            {
                let mut accept = |result: Option<(Image, materialcraft_nodes::atomic::BlurExecution)>| {
                    if let Some((_, adapter)) = &result {
                        if let Some(work) = options.device_work {
                            work.lock().unwrap_or_else(std::sync::PoisonError::into_inner).record(&node.def, adapter);
                        }
                        if let Some(count) = options.gpu_progress {
                            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    if options.cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) {
                        return Err("cook cancelled".into());
                    }

                    Ok(result.map(|(image, adapter)| {
                        gpu = Some(Arc::new(adapter));
                        image
                    }))
                };
                match node.def.as_str() {
                    "directional_warp" => materialcraft_nodes::atomic::directional_warp_with(&context, &mut |image, map, sampling| {
                        accept(executor.directional_warp(image, map, sampling, options.cancel))
                    }),
                    "blur" => materialcraft_nodes::atomic::blur_with(&context, &mut |image, passes, format| {
                        accept(executor.execute(image, passes, format, options.cancel))
                    }),
                    _ => materialcraft_nodes::atomic::directional_blur_with(&context, &mut |image, passes, format| {
                        accept(executor.execute(image, passes, format, options.cancel))
                    }),
                }
            } else if dynamic_blend_opacity {
                materialcraft_nodes::atomic::blend_with_opacity(&context, true)
            } else {
                (definition.cook)(&context)
            };
            let selected = if node.def == "blend" && !dynamic_blend_opacity {
                materialcraft_nodes::atomic::blend_selected_input(&context).and_then(|slot| catalog_inputs.get(slot).copied().flatten())
            } else {
                None
            };
            result.map(|images| {
                images
                    .into_iter()
                    .map(|image| {
                        // Bridges retain their source pixels; filters store their declared precision
                        let image = if sliced_warp || gpu.is_some() || matches!(node.def.as_str(), "output" | "dot") {
                            image
                        } else {
                            crate::output_precision::apply(image, base.format)
                        };

                        // A Blend that selects a compatible texture retains its available sampling levels
                        if let Some((NodeOutput::BaseLevel(source), source_base)) = selected
                            && source_base.format == base.format
                            && source.kind() == image.kind()
                            && (source.width(), source.height()) == (w, h)
                        {
                            return NodeOutput::BaseLevel(image);
                        }

                        NodeOutput::Image(image)
                    })
                    .collect()
            })
        }
    } else {
        Err(format!("unknown node `{}`", node.def))
    };

    // Cooked values serve parameter controls; authoring graphs stay in the document
    inspection_parameters(node, &mut parameters);
    let result = match result {
        Ok(outputs) if outputs.len() == output_ports.len().max(1) || output_ports.is_empty() => {
            // Inspect storage without mapping the device plane
            if gpu.is_none()
                && !node.disabled
                && node.def != "graph_instance"
                && outputs.iter().any(|output| matches!(output, NodeOutput::Image(_) | NodeOutput::BaseLevel(_) | NodeOutput::BoundBitmap { .. }))
                && let Some(work) = options.device_work
            {
                let mut work = work.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                *work.host_images.entry(node.def.clone()).or_default() += 1;
            }
            let outputs = Arc::new(outputs);
            let base = output_bases.as_deref().and_then(|ports| ports.first()).copied().unwrap_or(base);
            NodeResult { base, base_values, parameters, outputs, output_bases, error: None, ms: (now_ms() - started_ms) as f32, key, cached: false, gpu }
        }
        Ok(outputs) => fail(format!("`{}` made {} images for {} outputs", node.def, outputs.len(), output_ports.len()), key),
        Err(error) => fail(error, key),
    };

    reuse.record(&result);
    result
}

pub(crate) fn materialize<'a>(image: &'a MaterialImage, options: &Options<'_>) -> Option<&'a Image> {
    let host = image.host()?;
    record_readback(image.take_download_bytes(), options);
    Some(host)
}

fn record_readback(bytes: u64, options: &Options<'_>) {
    if bytes != 0
        && let Some(work) = options.device_work
    {
        let mut work = work.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        work.readback_bytes = work.readback_bytes.saturating_add(bytes);
    }
}

// Image reads inside an instance retain the caller texture's dimensions, depth and available mip levels.
fn wired_texture<'a>(options: &'a Options<'_>, bridge: &Node) -> Option<WiredInput<'a>> {
    let kind = match bridge.def.as_str() {
        "input_color" => Kind::Color,
        "input_grayscale" => Kind::Gray,
        _ => return None,
    };
    if bridge.disabled {
        return None;
    }
    let name = identifier(bridge);
    let format = *options.input_formats.get(&name)?;
    if let Some((output @ NodeOutput::Device(image), _)) = options.device_inputs.get(&name) {
        return (image.kind == kind).then_some(WiredInput { image: MaterialInput::Device(image), format, base_level: false, device_output: Some(output) });
    }
    let image = options.inputs.get(&name)?;
    (image.kind() == kind).then_some(WiredInput {
        image: MaterialInput::Host(image),
        format,
        base_level: options.base_level_inputs.contains(&name),
        device_output: None,
    })
}
