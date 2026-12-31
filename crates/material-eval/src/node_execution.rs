use crate::{Cache, Cooked, NodeOutput, NodeResult, Options, Port, ResolvedBaseParameters, identifier};
use crate::{
    cache_key::{hash_of, image_key, variable_key},
    graph_instance::cook_instance,
    parameter::{ResolvedParameters, inspection_parameters, resolve_parameters},
    prepared_graph::PreparedGraph,
    value_execution::evaluate_value,
};
use craft_texture::{Image, Kind};
use materialcraft_core::{Node, OutputFormat, Package, Value};
use materialcraft_nodes::{CANCELED, CookContext, MAX_IMAGE_INPUTS, NodeDefinition, find};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

mod bound_variables;
pub(crate) use bound_variables::BoundVariables;

/// The magenta image a failed node shows
fn error_image(w: u32, h: u32) -> Image {
    Image::filled(w, h, Kind::Color, [1.0, 0.0, 1.0, 1.0])
}

/// The connected images and values of a node, by port order, with their keys.
struct Inputs<'a> {
    /// Image inputs only. The value ports are in `variables`.
    images: Vec<Option<Image>>,
    formats: Vec<OutputFormat>,
    incoming: Vec<Option<(&'a NodeOutput, ResolvedBaseParameters)>>,
    keys: Vec<u64>,
    base_level_only: [bool; MAX_IMAGE_INPUTS + 1],
    background: Option<ResolvedBaseParameters>,
    error: Option<String>,
}

fn gather<'a>(
    prepared: &PreparedGraph<'_>,
    node: &Node,
    cooked: &'a Cooked,
    options: &Options<'_>,
    variables: &mut Cow<'_, BTreeMap<String, Value>>,
    fixed: &mut Cow<'_, [String]>,
) -> Inputs<'a> {
    let mut inputs = Inputs {
        images: Vec::new(),
        formats: Vec::new(),
        incoming: Vec::new(),
        keys: Vec::new(),
        base_level_only: [false; MAX_IMAGE_INPUTS + 1],
        background: None,
        error: None,
    };
    for port in prepared.ports(node.id).0 {
        let connection = prepared.image_edge(node.id, &port.id);
        let source = connection.and_then(|connection| {
            let result = cooked.nodes.get(&connection.from)?;
            let index = prepared.ports(connection.from).1.iter().position(|output| output.id == connection.from_port)?;
            Some((result.outputs.get(index)?, result.key ^ hash_of(&index), result.output_base(index)?))
        });
        inputs.keys.push(source.map_or(0, |(_, key, base)| {
            // Instance ports can inherit their displayed extent from any of the caller's inputs
            if node.def == "graph_instance" { hash_of(&(key, base.scales_with_parent.then_some(base.parent_extent))) } else { key }
        }));
        let output = source.map(|source| source.0);

        if let Some(expected) = port.value_type {
            let value = match output {
                Some(output) => {
                    let value = output.as_value().filter(|value| materialcraft_core::ValueType::of(value) == Some(expected));
                    if value.is_none() {
                        inputs.error = Some(format!("input '{}' requires {}", port.id, expected.label()));
                    }
                    value.cloned().unwrap_or_else(|| expected.default_value())
                }
                None => expected.default_value(),
            };

            variables.to_mut().insert(port.id.clone(), value);
            if fixed.contains(&port.id) {
                fixed.to_mut().retain(|name| name != &port.id);
            }
        } else {
            if output.is_some_and(|output| output.as_value().is_some()) && !matches!(node.def.as_str(), "output" | "dot") {
                inputs.error = Some(format!("input `{}` requires an image", port.id));
            }

            let bridge = connection.and_then(|edge| prepared.index.node(edge.from));
            let reads_wire =
                options.depth != 0 && matches!(node.def.as_str(), "pixel_processor" | "value_processor" | "fx_map" | "blur" | "directional_blur");
            let wired = bridge.filter(|_| reads_wire).and_then(|bridge| wired_texture(options, bridge));
            if node.def == "fx_map"
                && let Some(level) = inputs.base_level_only.get_mut(inputs.images.len())
            {
                *level = wired.as_ref().map_or(matches!(output, Some(NodeOutput::BaseLevel(_))), |input| input.base_level);
                if port.id == "background" {
                    inputs.background = if wired.is_some() {
                        bridge.and_then(|bridge| options.input_bases.get(&identifier(bridge))).copied()
                    } else {
                        source.map(|(_, _, base)| base)
                    };
                }
            }
            let stored = source.and_then(|(output, _, base)| output.texture(base.format));
            let image = wired.map(|input| (input.image, input.format)).or(stored);
            inputs.images.push(image.map(|(input, _)| input.clone()));
            inputs.formats.push(image.map_or(OutputFormat::F32, |(_, format)| format));
        }

        inputs.incoming.push(source.map(|(output, _, base)| (output, base)));
    }
    inputs
}

/// The image of a graph input, with its storage and binding metadata.
struct InputImage {
    image: Image,
    /// The format of the node that a caller wired to this input.
    upstream: Option<OutputFormat>,
    bitmap: Option<OutputFormat>,
    base_level: bool,
}

impl InputImage {
    fn new(package: &Package, graph_index: usize, node: &Node, options: &Options<'_>, image: &Image) -> Self {
        let name = identifier(node);
        if options.inputs.contains_key(&name) {
            return Self {
                image: image.clone(),
                upstream: options.input_formats.get(&name).copied(),
                bitmap: options.bitmap_formats.get(&name).copied(),
                base_level: options.base_level_inputs.contains(&name),
            };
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
        Self { image: image.clone(), upstream: None, bitmap, base_level: false }
    }

    /// Resize the image to the input node and convert it to the node's kind and precision.
    fn draw(self, size: (u32, u32), kind: Kind, base: ResolvedBaseParameters, wired: bool) -> NodeOutput {
        let Self { image, upstream, bitmap, base_level } = self;
        let format = upstream.unwrap_or(OutputFormat::F32);
        let source = bitmap.unwrap_or(format);
        if !wired && let Some(output) = crate::external_image::resize(&image, size, kind, source, base.format) {
            return output;
        }

        let (base_level, image) = if wired {
            let unchanged = image.kind() == kind && (image.width(), image.height()) == size && format == base.format;
            (base_level && unchanged, materialcraft_nodes::resize_connected_image(image, size, kind, format, base.format, base.tiling))
        } else {
            let base_level = crate::external_image::base_level_only(&image, size, kind, source, base.format);
            (base_level, materialcraft_nodes::resize_bound_image(image, size, kind, format, base.format, [false; 2]))
        };
        if base_level { NodeOutput::BaseLevel(image) } else { NodeOutput::Image(image) }
    }
}

/// The properties an input node takes from the image that a caller wired to it.
fn bridge_base(prepared: &PreparedGraph<'_>, node: &Node, options: &Options<'_>) -> Option<ResolvedBaseParameters> {
    if !matches!(node.def.as_str(), "input_color" | "input_grayscale") {
        return None;
    }

    let source = options.input_bases.get(&identifier(node))?;

    // This wire controls the size but the bridge sets its own storage precision
    Some(ResolvedBaseParameters {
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
}

/// Whether the node's drawing code reads the variables that describe its size, tiling and pixels.
fn reads_base_variables(node: &Node) -> bool {
    !node.functions.is_empty()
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
}

/// The content of the graph that an instance draws, and whether its pixels depend on the caller's seed.
struct InstanceKey {
    digest: u64,
    static_instance: bool,
    independent: bool,
}

fn instance_key(
    package: &Package,
    node: &Node,
    calls: &crate::graph_calls::GraphCalls<'_>,
    options: &Options<'_>,
    cache: &Mutex<Cache>,
) -> InstanceKey {
    let registry = options.registry.unwrap_or(package);
    let Some((source, index, graph)) = crate::graph_instance::resolve(registry, package, node) else {
        return InstanceKey { digest: 0, static_instance: false, independent: false };
    };

    // SBS call sites can expose different names, types and orders for the same source
    let interface = node.instance.as_ref().map(|instance| (&instance.inputs, &instance.outputs));
    let mut digests = calls.digests.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let digest = digests.get_cached(registry, source, index, Some(cache));
    let static_instance = digests.independent_of_context(registry, source, index);
    InstanceKey {
        digest: hash_of(&(digest, interface)),
        static_instance,
        independent: static_instance || graph.seed_mode == materialcraft_core::ParameterInheritance::Absolute,
    }
}

/// What a catalog node draws from, after its inputs and parameters are resolved.
struct Drawing<'a> {
    package: &'a Package,
    prepared: &'a PreparedGraph<'a>,
    cooked: &'a Cooked,
    node: &'a Node,
    definition: &'a NodeDefinition,
    base: ResolvedBaseParameters,
    background_tiling: Option<[bool; 2]>,
    base_level_only: &'a [bool],
    dynamic_blend_opacity: bool,
    catalog_ports: &'a [Port],
    catalog_inputs: &'a [Option<(&'a NodeOutput, ResolvedBaseParameters)>],
    parameters: &'a BTreeMap<String, Value>,
    bindings: &'a BoundVariables<'a>,
    options: &'a Options<'a>,
}

impl Drawing<'_> {
    /// Normalize sized inputs at working precision but preserve pattern sampling precision.
    fn store_inputs(&self, (w, h): (u32, u32), images: &mut [Option<Image>], formats: &mut [OutputFormat]) {
        let definition = self.node.def.as_str();
        let stores = match self.base.format {
            OutputFormat::F16 => matches!(definition, "blend" | "fx_map" | "levels" | "sharpen" | "blur"),
            OutputFormat::F32 => definition == "blur",
            _ => false,
        };
        if !stores {
            return;
        }

        for ((image, format), port) in images.iter_mut().zip(formats).zip(self.catalog_ports) {
            if (definition != "fx_map" || port.id == "background")
                && matches!(format, OutputFormat::U8 | OutputFormat::U16 | OutputFormat::Inherit)
                && let Some(image) = image
                && (image.width(), image.height()) == (w, h)
                && self.prepared.source_base(self.node.id, &port.id, self.cooked).is_some_and(|source| source.dynamic_size != self.base.dynamic_size)
            {
                *image = crate::output_precision::apply(image.clone(), self.base.format);
                if definition == "blur" {
                    // Fractional blur taps use the working texture's sampler
                    *format = self.base.format;
                }
            }
        }
    }

    /// The node's images, and whether its function or pattern reads a live input of the graph.
    fn draw(&self, (w, h): (u32, u32), mut images: Vec<Option<Image>>, mut formats: Vec<OutputFormat>) -> Result<(Vec<NodeOutput>, bool), String> {
        let Self { node, base, options, .. } = *self;
        if let (Some(tiling), Some(Some(image)), Some(&source)) = (self.background_tiling, images.first_mut(), formats.first())
            && let Some(filtered) = materialcraft_nodes::pattern::direct_background_sample(image, (w, h), source, tiling)
        {
            *image = filtered;
        }
        self.store_inputs((w, h), &mut images, &mut formats);
        let context = CookContext {
            input_formats: &formats,
            format: base.format,
            w,
            h,
            seed: base.seed,
            tile: base.tiling[0] && base.tiling[1],
            inputs: &images,
            params: self.parameters,
            resource: &|name: &str| options.decode_resource(name),
            vars: self.bindings,
        };
        let stored = |image| crate::output_precision::apply(image, base.format);
        let images = match node.def.as_str() {
            "bitmap" => return crate::external_image::bitmap(&context, self.package, options.cancel).map(|output| (vec![output], false)),
            "fx_map" => {
                let drawn =
                    materialcraft_nodes::pattern::cook_with_image_dependencies(&context, self.base_level_only, base.bound_image, options.cancel);
                return drawn.map(|(image, reads_input)| (vec![NodeOutput::Image(stored(image))], reads_input));
            }
            "pixel_processor" => {
                let drawn = materialcraft_nodes::function::pixel_processor_with_dependencies(&context, options.cancel);
                return drawn.map(|(image, reads_input)| (vec![NodeOutput::Image(stored(image))], reads_input));
            }
            "text" if !matches!(context.text("fontdata"), "" | materialcraft_nodes::atomic::BUILTIN_STROKE_FONT) => {
                match self.package.resource(context.text("fontdata")) {
                    Some(font) => materialcraft_nodes::atomic::text_with_font(&context, font.bytes.as_slice()),
                    None => (self.definition.cook)(&context),
                }
            }
            _ if self.dynamic_blend_opacity => materialcraft_nodes::atomic::blend_with_opacity(&context, true),
            _ => (self.definition.cook)(&context),
        }?;
        let selected = if node.def == "blend" && !self.dynamic_blend_opacity {
            materialcraft_nodes::atomic::blend_selected_input(&context).and_then(|slot| self.catalog_inputs.get(slot).copied().flatten())
        } else {
            None
        };
        let outputs = images.into_iter().map(|image| {
            // Bridges retain their source pixels; filters store their declared precision
            let image = if matches!(node.def.as_str(), "output" | "dot") { image } else { stored(image) };

            // A Blend that selects a compatible texture retains its available sampling levels
            if let Some((NodeOutput::BaseLevel(source), source_base)) = selected
                && source_base.format == base.format
                && source.kind() == image.kind()
                && (source.width(), source.height()) == (w, h)
            {
                return NodeOutput::BaseLevel(image);
            }

            NodeOutput::Image(image)
        });
        Ok((outputs.collect(), false))
    }
}

#[allow(clippy::too_many_arguments)] // what one node of a cook reads and shares
#[allow(clippy::cognitive_complexity)] // one step of a cook, in the order that its key and its result depend on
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
) -> NodeResult {
    let (input_ports, output_ports) = prepared.ports(node.id);
    let definition = find(&node.def);
    let mut variables = Cow::Borrowed(graph_variables);
    let mut fixed = Cow::Borrowed(options.literal_inputs.as_slice());
    let inputs = gather(prepared, node, cooked, options, &mut variables, &mut fixed);
    let Inputs { images, formats, incoming, keys: input_keys, .. } = inputs;

    // Named value sockets precede catalog inputs. Instances keep the full declared argument order
    let offset = if node.def == "graph_instance" { 0 } else { input_ports.len() - images.len() };
    let catalog_inputs = &incoming[offset..];
    let input_base = prepared.input_base(node.id, cooked).or_else(|| bridge_base(prepared, node, options));
    let mut assigned_integers = Vec::new();
    let mut pattern_writes = (node.def == "fx_map").then_some(&mut assigned_integers);
    let resolved = crate::resolved_base_parameters::evaluate(
        &node.base,
        input_base,
        prepared.parent_base,
        &mut variables,
        &fixed,
        pattern_writes.as_deref_mut(),
    );
    let (mut base, base_error) = match resolved {
        Ok(base) => (base, None),
        Err(error) => (ResolvedBaseParameters::resolve(&node.base, input_base, prepared.parent_base), Some(error)),
    };

    if node.disabled
        && let Some(input) = input_base
    {
        base = input;
    }

    let (w, h) = crate::node_size::limit(base.size, options.max_size);
    let fail = |message: String, key: u64| NodeResult {
        base,
        parameters: BTreeMap::new(),
        outputs: if options.canceled() {
            Arc::default()
        } else {
            // One texel is enough to show which output failed
            Arc::new(vec![NodeOutput::Image(error_image(1, 1)); output_ports.len().max(1)])
        },
        output_bases: None,
        error: Some(message),
        key,
        cached: false,
    };
    let earlier = prepared.base_error.as_ref().map(|(_, message)| message.clone()).or(base_error).or(inputs.error);
    if let Some(error) = earlier {
        return fail(error, 0);
    }

    if reads_base_variables(node) {
        base.variables(variables.to_mut());
    }
    let ResolvedParameters { values: mut parameters, instance_literals, dynamic_blend_opacity, bound_image_property } =
        match resolve_parameters(package, node, definition, &mut variables, base, &fixed, pattern_writes) {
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
    let base = ResolvedBaseParameters { bound_image, ..base };
    let background_tiling = inputs.background.filter(|source| source.dynamic_size == base.dynamic_size).map(|source| source.tiling);
    if matches!(node.def.as_str(), "blur" | "emboss") {
        variables.to_mut().insert("$pixelsize".into(), Value::Float2(base.pixel_size));
    }
    let bindings = BoundVariables { values: &variables, fixed: &fixed, assigned_integers: &assigned_integers };
    let input_image = input_image.map(|image| InputImage::new(package, graph_index, node, options, image));

    // Reuse the upstream port key to avoid hashing the pixels of a wired image
    let wired = options.depth != 0 && input_image.as_ref().is_some_and(|input| input.upstream.is_some());
    let resource_hash = match parameters.get(crate::cache_key::resource_parameter(node)) {
        Some(Value::Text(name)) => package.resource(name).map_or(0, |r| r.bytes.content_hash()),
        _ => 0,
    };
    let (variables_key, uses_random) = variable_key(node, &parameters, &bindings);
    let instance = (node.def == "graph_instance").then(|| instance_key(package, node, calls, options, cache));
    let independent = instance.as_ref().map_or_else(
        || crate::cache_key::seed_independent(&node.def) || matches!(node.def.as_str(), "pixel_processor" | "value_processor") && !uses_random,
        |instance| instance.independent,
    );
    let key = hash_of(&(
        &node.def,
        serde_json::to_string(&parameters).unwrap_or_default(),
        (dynamic_blend_opacity, bound_image, background_tiling),
        (
            w,
            h,
            (!independent).then_some(base.seed),
            node.disabled,
            base.size,
            base.size_underflow,
            // Other nodes cache only pixels and resolve their display properties again on a hit
            (
                base.dynamic_size,
                base.bound_size,
                matches!(node.def.as_str(), "graph_instance" | "fx_map" | "pixel_processor")
                    .then_some(base.scales_with_parent.then_some(base.parent_extent)),
            ),
            base.format,
            base.tiling,
            base.pixel_ratio,
            base.pixel_size.map(f32::to_bits),
        ),
        &input_keys,
        resource_hash,
        // Child outputs can exceed the instance size, so their cap is independent of w/h
        instance.map(|instance| {
            let env = options.environment;
            let environment = (!instance.static_instance).then_some((env.time_seconds.to_bits(), env.uv_tile, env.normal_format));
            (instance.digest, options.max_size, environment)
        }),
        input_image.as_ref().map(|input| (image_key(&input.image, cache), input.upstream, input.bitmap, wired, input.base_level)),
        (variables_key, &instance_literals),
    ));
    if let Some(mut outputs) = reuse.lookup(key, cache) {
        // The caller owns the seed on every port even when a child's pixels are invariant
        if independent
            && let Some(bases) = &mut outputs.bases
            && bases.iter().any(|port| port.seed != base.seed)
        {
            for port in Arc::make_mut(bases) {
                port.seed = base.seed;
            }
        }
        inspection_parameters(node, &mut parameters);
        let base = outputs.bases.as_deref().and_then(|ports| ports.first()).copied().unwrap_or(base);
        return NodeResult { base, parameters, outputs: outputs.values, output_bases: outputs.bases, error: None, key, cached: true };
    }

    if options.canceled() {
        return fail(CANCELED.into(), key);
    }

    // An instance's nodes are charged one by one. Value nodes draw nothing, but any disabled node can draw an empty image.
    if (node.disabled || !matches!(node.def.as_str(), "graph_instance" | "input_value" | "value_processor"))
        && let Err(error) = options.charge(w, h)
    {
        return fail(error, key);
    }

    let mut output_bases: Option<Arc<[_]>> = None;
    let result: Result<Vec<NodeOutput>, String> = if node.disabled {
        let input = if let Some(primary) = prepared.primary_input(node.id) {
            input_ports.iter().position(|port| port.id == primary).and_then(|index| incoming.get(index)).copied().flatten()
        } else {
            incoming.iter().zip(input_ports).find_map(|(output, port)| if node.input_values.contains_key(&port.id) { None } else { *output })
        };
        let output = input.map_or_else(|| NodeOutput::Image(Image::filled(w, h, Kind::Gray, [0.0; 4])), |(output, _)| output.clone());
        Ok(vec![output; output_ports.len().max(1)])
    } else if node.def == "input_value" {
        let value = variables.get(&identifier(node)).or_else(|| parameters.get("default")).cloned().unwrap_or(Value::Float(0.0));
        Ok(vec![NodeOutput::Value(value)])
    } else if node.def == "value_processor" {
        let sample = |index: usize, uv, bilinear, repeat| {
            if options.canceled() {
                return Err(CANCELED.to_owned());
            }

            let Some(image) = images.get(index).and_then(Option::as_ref) else { return Ok(None) };
            Ok(Some((materialcraft_nodes::sample_uniform(image, uv, formats[index], bilinear, repeat), image.kind())))
        };
        let tile = base.tiling[0] && base.tiling[1];
        evaluate_value(&parameters, &bindings, base.seed, [w, h], &sample, tile).map(|value| vec![NodeOutput::Value(value)])
    } else if matches!(node.def.as_str(), "output" | "dot")
        && let Some(Some((output, _))) = catalog_inputs.first()
        && (output.as_value().is_some()
            || matches!(output, NodeOutput::BaseLevel(stored) | NodeOutput::BoundBitmap { stored, .. } if (stored.width(), stored.height()) == (w, h)))
    {
        Ok(vec![(*output).clone()])
    } else if let Some(input) = input_image {
        let kind = if node.def == "input_grayscale" { Kind::Gray } else { Kind::Color };
        Ok(vec![input.draw((w, h), kind, base, wired)])
    } else if node.def == materialcraft_core::MISSING_NODE {
        let name = if node.label.is_empty() { "this node" } else { node.label.as_str() };

        Err(format!("unsupported node `{name}`"))
    } else if node.def == "graph_instance" {
        cook_instance(package, calls, node, input_ports, output_ports, &incoming, &parameters, &instance_literals, base, options).await.map(|ports| {
            let (values, bases): (Vec<_>, Vec<_>) = ports.into_iter().unzip();
            output_bases = Some(bases.into());
            values
        })
    } else if let Some(definition) = definition {
        let drawing = Drawing {
            package,
            prepared,
            cooked,
            node,
            definition,
            base,
            background_tiling,
            base_level_only: &inputs.base_level_only,
            dynamic_blend_opacity,
            catalog_ports: &input_ports[offset..],
            catalog_inputs,
            parameters: &parameters,
            bindings: &bindings,
            options,
        };
        drawing.draw((w, h), images, formats).map(|(outputs, reads_input)| {
            // Cache the drawing program's dependency on graph inputs alongside its pixels
            if reads_input && !bound_image {
                output_bases = Some(Arc::from([ResolvedBaseParameters { bound_image: true, ..base }]));
            }
            outputs
        })
    } else {
        Err(format!("unknown node `{}`", node.def))
    };

    // Cooked values serve parameter controls; authoring graphs stay in the document
    inspection_parameters(node, &mut parameters);
    let result = match result {
        Ok(outputs) if outputs.len() == output_ports.len().max(1) || output_ports.is_empty() => {
            let base = output_bases.as_deref().and_then(|ports| ports.first()).copied().unwrap_or(base);
            NodeResult { base, parameters, outputs: Arc::new(outputs), output_bases, error: None, key, cached: false }
        }
        Ok(outputs) => fail(format!("`{}` made {} images for {} outputs", node.def, outputs.len(), output_ports.len()), key),
        Err(error) => fail(error, key),
    };

    reuse.record(&result);
    result
}

struct WiredInput<'a> {
    image: &'a Image,
    format: OutputFormat,
    base_level: bool,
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
    let image = options.inputs.get(&name).filter(|image| image.kind() == kind)?;
    Some(WiredInput { image, format, base_level: options.base_level_inputs.contains(&name) })
}
