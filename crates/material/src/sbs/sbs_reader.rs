use super::base_parameters::read_base_params;
use super::connection::connect_all;
use super::constant::{NODE_HALF_SIZE, SELF_DEPENDENCY};
use super::embedded::decode_embedded_bounded;
use super::embedded_error::EmbeddedError;
use super::filter_map::{BASE_PARAMS, FilterMap, HANDLED_PARAMS, filter_by_sbs_name};
use super::function_graph;
use super::input_bridge::InputBridge;
use super::node_parameter::fallback;
use super::output_bridge::OutputBridge;
use super::placeholder::{add_placeholder_inputs, fill_placeholder, placeholder_outputs};
use super::port_metadata;
use super::read_node::ReadNode;
use super::sbs_value::{SbsValue, exposed_default, sbs_constant, to_natural_value, to_param_value};
use super::type_code;
use super::warnings::Warnings;
use super::xml::{child_element, child_value, children_named, parse_floats, string_parameter};
use materialcraft_core::{
    BaseParameter, ComponentUsage, Connection, ExposedParameter, Graph, MAX_SIZE_LOG2, MIN_SIZE_LOG2, MISSING_NODE, Node, NodeId, OutputFormat,
    Package, ParameterInheritance, Resource, ResourceBytes, Value,
};
use materialcraft_nodes::find;
use roxmltree::Node as XmlNode;
use std::collections::{HashMap, HashSet};

pub(super) struct SbsReader<'text, 'warnings> {
    pub(super) inflation_work: std::cell::Cell<u64>,
    /// Bytes of pictures and fonts that can still be read
    pub(super) resource_budget: &'warnings std::cell::Cell<u64>,
    pub(super) pattern_function_nodes_left: usize,
    pub(super) text: &'text str,
    pub(super) warnings: &'warnings mut Warnings,
    pub(super) dependencies: HashMap<String, String>,
    pub(super) graph_names: HashSet<String>,
    pub(super) unique_materials: HashMap<String, Option<String>>,
    pub(super) resource_names: HashMap<String, String>,
    pub(super) external_resource_names: HashMap<(String, String), String>,
    pub(super) direct_resource_names: HashMap<String, String>,
    pub(super) used_resource_names: HashSet<String>,
}

impl<'text> SbsReader<'text, '_> {
    pub(super) fn collect_items<'a>(
        &mut self,
        content: XmlNode<'a, 'text>,
        folder: &str,
        pkg: &mut Package,
        graphs: &mut Vec<(String, XmlNode<'a, 'text>)>,
        linked: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> crate::Result<()> {
        // Full paths are retained by the document. Charge their expanded bytes before constructing them.
        let mut path_bytes = craft_sbs::MAX_SBS_BYTES;
        let mut pending = vec![(folder.to_string(), content)];
        while let Some((folder, content)) = pending.pop() {
            for item in content.children().filter(|child| child.is_element()) {
                let identifier = child_value(item, "identifier").unwrap_or("").trim().to_string();
                let length = folder.len().saturating_add(usize::from(!folder.is_empty())).saturating_add(identifier.len());
                path_bytes = path_bytes
                    .checked_sub(length as u64)
                    .ok_or_else(|| crate::FormatError::BadPackage("expanded item paths exceed the document byte budget".into()))?;
                let path = if folder.is_empty() { identifier.clone() } else { format!("{folder}/{identifier}") };

                match item.tag_name().name() {
                    "graph" | "function" => graphs.push((path, item)),
                    "group" => {
                        if identifier.is_empty() || identifier.contains('/') {
                            self.warnings.add(format!("invalid folder `{path}` was flattened"));
                            if let Some(group_content) = child_element(item, "content") {
                                pending.push((folder.clone(), group_content));
                            }
                            continue;
                        }

                        pkg.folders.push(path.clone());
                        if let Some(description) = child_value(item, "desc").filter(|text| !text.is_empty()) {
                            pkg.folder_descriptions.insert(path.clone(), description.into());
                        }

                        if let Some(group_content) = child_element(item, "content") {
                            pending.push((path, group_content));
                        }
                    }
                    "resource" => {
                        let name = self.read_resource(item, &identifier, &path, pkg, linked);
                        if let Some(resource) = pkg.resources.last_mut().filter(|resource| resource.name == name) {
                            if let Some(attributes) = child_element(item, "attributes") {
                                resource.attributes = super::graph_attributes::read(attributes);
                            } else {
                                resource.attributes.description = child_value(item, "desc").unwrap_or_default().into();
                            }
                        }
                        self.resource_names.insert(path, name);
                    }
                    "mdl_graph" | "mdlGraph" => self.warnings.add(format!("MDL graph `{path}` is not supported")),
                    other => self.warnings.add(format!("package item <{other}> `{path}` is not supported")),
                }
            }
        }
        Ok(())
    }

    pub(super) fn read_resource(
        &mut self,
        item: XmlNode,
        identifier: &str,
        path: &str,
        pkg: &mut Package,
        linked: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> String {
        let kind = child_value(item, "type").unwrap_or("bitmap");
        let format = child_value(item, "format").unwrap_or("png").trim().to_ascii_lowercase();
        let source = child_element(item, "source");
        let external_copy = source.and_then(|source| child_element(source, "externalcopy")).and_then(|copy| child_value(copy, "filename"));
        let fallback_filename = format!("{identifier}.{format}");
        if let Some(target) = [external_copy, child_value(item, "filepath"), Some(fallback_filename.as_str())]
            .into_iter()
            .flatten()
            .find_map(super::resource_replacement::target)
        {
            return super::resource_replacement::load(self, pkg, identifier, path, &target, linked);
        }

        let external = source
            .and_then(|source| child_element(source, "externalcopy"))
            .and_then(|copy| child_value(copy, "filename"))
            .filter(|path| !path.is_empty())
            .or_else(|| child_value(item, "filepath"));
        let font =
            kind == "font" || super::resource_replacement::is_font(&fallback_filename) || external.is_some_and(super::resource_replacement::is_font);
        let mut bytes: Option<Vec<u8>> = None;
        let mut loaded_source = "";
        let mut why_missing = String::new();

        if let Some(embedded) = source.and_then(|s| child_element(s, "binembedded")) {
            let encoded = child_value(embedded, "strdata").unwrap_or("");
            match decode_embedded_bounded(encoded, self.resource_budget.get(), &self.inflation_work) {
                Ok(data) if !font || !data.is_empty() => {
                    // The decoder checked the retained length
                    self.resource_budget.set(self.resource_budget.get().saturating_sub(data.len() as u64));
                    bytes = Some(data);
                }
                Ok(_) => why_missing = "its embedded font data is empty".into(),
                Err(error @ (EmbeddedError::Budget | EmbeddedError::WorkBudget)) => {
                    // Reject a budget error to preserve inline asset precedence
                    self.warnings.add(format!("resource `{path}`: {error}"));
                    return unique_name(&mut self.used_resource_names, if identifier.is_empty() { "resource" } else { identifier });
                }
                Err(e) => why_missing = format!("its embedded data is damaged ({e})"),
            }
        }

        if bytes.is_none() {
            let external_copy = source.and_then(|s| child_element(s, "externalcopy")).and_then(|e| child_value(e, "filename"));
            for file in [external_copy, child_value(item, "filepath")].into_iter().flatten().filter(|p| !p.trim().is_empty()) {
                if file.contains("://") && !file.starts_with("sbs://") {
                    why_missing = format!("it links to `{file}`, which is not available");
                    continue;
                }

                match linked(file) {
                    Some(data) if !font || !data.is_empty() => {
                        bytes = Some(data);
                        loaded_source = file;
                        break;
                    }
                    Some(_) => why_missing = format!("its font file `{file}` is empty"),
                    None => why_missing = format!("its file `{file}` was not found next to the package"),
                }
            }
        }

        let name = unique_name(&mut self.used_resource_names, if identifier.is_empty() { "resource" } else { identifier });
        match bytes {
            Some(data) => {
                let ext = if kind == "svg" { "svg".to_string() } else { format };

                let mut resource = Resource::new(name.clone(), crate::safe_file_name(&format!("{name}.{ext}")), ResourceBytes::new(data));

                // Keep the link as well as the loaded bytes so library saves can retain shared assets
                resource.source = loaded_source.into();
                resource.folder = path.rsplit_once('/').map_or("", |(folder, _)| folder).into();
                pkg.resources.push(resource);
            }
            None => {
                let why = if why_missing.is_empty() { "it has no data".to_string() } else { why_missing };
                let extension = if kind == "svg" { "svg" } else { &format };
                let filename = format!("{name}.{extension}");
                let filename = if font {
                    external.and_then(|path| path.rsplit(['/', '\\']).next()).filter(|file| !file.is_empty()).unwrap_or(&filename)
                } else {
                    &filename
                };
                let mut resource = Resource::new(name.clone(), crate::safe_file_name(filename), ResourceBytes::new(Vec::new()));
                resource.source = external.unwrap_or("").into();
                resource.folder = path.rsplit_once('/').map_or("", |(folder, _)| folder).into();
                pkg.resources.push(resource);
                self.warnings.add(format!("resource `{path}` could not be loaded: {why}"));
            }
        }

        name
    }

    pub(super) fn resolve_reference(&self, url: &str) -> (String, Option<String>) {
        let url = url.trim();
        let rest = url.strip_prefix("pkg:///").or_else(|| url.strip_prefix("pkg://")).unwrap_or(url);
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let dependency = query.split('&').find_map(|kv| kv.strip_prefix("dependency=")).and_then(|uid| self.dependencies.get(uid).cloned());
        (path.trim_matches('/').to_string(), dependency)
    }

    pub(super) fn read_graph(&mut self, element: XmlNode<'_, 'text>, name: String) -> Graph {
        let mut graph = Graph::new(&name);

        // Older SBS files without a defaultParentSize option were opened at 1024 pixels
        graph.size = [10; 2];
        let mut base = read_base_params(child_element(element, "baseParameters"), self.warnings);
        use materialcraft_core::{GraphSizeOffset, SizeMode};
        graph.output_size_function = base.functions.remove(&BaseParameter::OutputSize);
        match base.size_mode {
            SizeMode::Absolute => graph.absolute_output_size = Some(base.size),
            SizeMode::RelativeToParent => graph.relative_output_size = Some(GraphSizeOffset::Parent(base.size)),
            SizeMode::RelativeToInput if base.size != [0; 2] => graph.relative_output_size = Some(GraphSizeOffset::Input(base.size)),
            SizeMode::RelativeToInput => {}
        }
        graph.format = if BaseParameter::Format.inheritance(&base) == ParameterInheritance::Absolute { base.format } else { OutputFormat::Inherit };
        graph.seed = base.seed;
        graph.seed_mode = base.seed_mode;
        graph.seed_function = base.functions.remove(&BaseParameter::RandomSeed);
        graph.pixel_size = base.pixel_size;
        graph.pixel_size_mode = base.pixel_size_mode;
        graph.pixel_ratio = base.pixel_ratio;
        graph.pixel_ratio_mode = base.pixel_ratio_mode;
        graph.tiling = base.tiling;
        graph.tiling_mode = base.tiling_mode;

        // The default parent size option ("11x11", log2 sizes)
        for option in child_element(element, "options").into_iter().flat_map(|o| children_named(o, "option")) {
            super::preview_binding::read(option, &mut graph);
            if child_value(option, "name") == Some("defaultParentSize") {
                read_parent_size(&mut graph, child_value(option, "value"), self.warnings);
            }
        }

        if let Some(attributes) = child_element(element, "attributes") {
            graph.attributes = super::graph_attributes::read(attributes);
            if let Some(size) = child_value(attributes, "physicalSize") {
                let mut components = size.split_whitespace().map(str::parse::<f32>);
                if let (Some(Ok(x)), Some(Ok(y)), Some(Ok(z)), None) = (components.next(), components.next(), components.next(), components.next())
                    && [x, y, z].iter().all(|component| component.is_finite() && *component >= 0.0)
                {
                    graph.physical_size = [x, y, z];
                } else {
                    self.warnings.add(format!("graph `{name}` has an invalid physical size"));
                }
            }
        }

        graph.metadata = port_metadata::read_entries(element, &self.dependencies);
        let text = |key| child_value(element, key).unwrap_or_default().to_owned();
        graph.material_model = text("materialcraftMaterialModel");
        graph.icon = text("materialcraftGraphIcon");
        graph.template.enabled = child_value(element, "materialcraftTemplate") == Some("1");
        graph.template.category = text("materialcraftTemplateCategory");
        graph.template.description = text("materialcraftTemplateDescription");
        graph.exclude_from_publication = child_value(element, "materialcraftExcludeFromPublication") == Some("1");
        graph.attributes.graph_type = child_value(element, "graphtype").map(graph_type).unwrap_or_default().to_string();

        if element.has_tag_name("function") {
            graph.function_type = child_value(element, "type").and_then(|code| code.parse().ok()).unwrap_or(0);
            self.read_graph_inputs(element, &mut graph);
            let dynamic = child_element(element, "paramValue").and_then(|value| child_element(value, "dynamicValue"));
            let function = dynamic.ok_or_else(|| "missing function body".to_string()).and_then(super::function_graph::read);
            graph.function = Some(match function {
                Ok(function) => function,
                Err(error) => {
                    self.warnings.add(format!("function graph `{name}`: {error}"));
                    materialcraft_core::FunctionGraph::default()
                }
            });
            return graph;
        }

        let image_inputs = self.read_graph_inputs(element, &mut graph);
        let outputs = read_graph_outputs(element, &self.dependencies);

        let mut read_nodes: HashMap<String, ReadNode> = HashMap::new();
        let comp_nodes: Vec<XmlNode> = child_element(element, "compNodes").into_iter().flat_map(|c| children_named(c, "compNode")).collect();
        for comp_node in &comp_nodes {
            let Some(uid) = child_value(*comp_node, "uid").map(str::to_string) else { continue };

            if read_nodes.contains_key(&uid) {
                self.warnings.add(format!("graph `{name}`: duplicate node uid {uid} skipped"));
                continue;
            }

            let node = self.read_node(&mut graph, *comp_node, &image_inputs, &outputs);
            if let Some(document_node) = graph.nodes.get_mut(node.index) {
                if document_node.def == "dot"
                    && let Some(name) = child_value(*comp_node, "userId").filter(|s| !s.is_empty())
                {
                    document_node.portal.get_or_insert_with(Default::default).name = name.into();
                }
                document_node.disabled = child_value(*comp_node, "materialcraftDisabled") == Some("1");
                if let Some(label) = child_value(*comp_node, "materialcraftLabel") {
                    document_node.label = label.to_owned();
                }

                // An external editor may have changed the label without updating our marker
                document_node.automatic_output_label = document_node.def == "output"
                    && child_value(*comp_node, "materialcraftAutomaticOutputLabel") == Some(document_node.label.as_str());

                if let Some(drivers) = child_element(*comp_node, "materialcraftDrivers") {
                    self.read_extra_drivers(document_node, drivers, &name);
                }
                if let Some(slots) = child_element(*comp_node, "materialcraftImageInputs") {
                    for slot in children_named(slots, "slot") {
                        let index = child_value(slot, "index").and_then(|number| number.parse::<u8>().ok());
                        let visible = child_value(slot, "visible");
                        if let (Some(index), Some("0" | "1")) = (index, visible)
                            && materialcraft_nodes::image_input_prefix(&document_node.def).is_some()
                            && document_node.image_inputs.insert(index, visible == Some("1")).is_none()
                        {
                            continue;
                        }

                        self.warnings.add(format!("graph `{name}`: invalid or duplicate image slot"));
                    }
                }
            }
            for input in child_element(*comp_node, "inputValues").into_iter().flat_map(|inputs| children_named(inputs, "compInputValue")) {
                let identifier = child_value(input, "identifier").unwrap_or("");
                let value_type = child_value(input, "type").and_then(|code| code.parse().ok()).and_then(materialcraft_core::ValueType::from_code);
                if let Some(value_type) = value_type
                    && let Some(document_node) = graph.nodes.get_mut(node.index)
                {
                    document_node.input_values.insert(identifier.to_string(), value_type);
                }
            }
            read_nodes.insert(uid, node);
        }

        let wires = self.read_wires(&mut graph, &comp_nodes, &read_nodes);
        connect_all(&mut graph, wires, self.warnings);
        let wired_inputs: std::collections::HashSet<_> = graph.connections.iter().filter(|c| c.to_port == "input").map(|c| c.to).collect();
        for node in &mut graph.nodes {
            if node.def == "curve" && wired_inputs.contains(&node.id) {
                node.params.insert("expose".into(), Value::Bool(false));
            }
        }
        graph
    }

    pub(super) fn read_graph_inputs(&mut self, element: XmlNode, graph: &mut Graph) -> HashMap<String, InputBridge> {
        let mut image_inputs = HashMap::new();
        let mut exposed_ids: HashSet<_> = graph.exposed.iter().map(|parameter| parameter.id.clone()).collect();
        let primary = child_value(element, "primaryInput");
        for input in child_element(element, "paraminputs").into_iter().flat_map(|p| children_named(p, "paraminput")) {
            let id = child_value(input, "identifier").unwrap_or("input").to_string();
            let uid = child_value(input, "uid").unwrap_or("");
            let code = child_value(input, "type").and_then(|t| t.trim().parse::<i64>().ok()).unwrap_or(type_code::FLOAT1);
            let image = matches!(code, type_code::COLOR_IMAGE | type_code::GRAY_IMAGE);
            if !image && exposed_ids.contains(&id) {
                continue;
            }

            let mut default = if image {
                let fallback = Value::Color([0.0, 0.0, 0.0, if code == type_code::GRAY_IMAGE { 1.0 } else { 0.0 }]);
                child_element(input, "defaultValue").and_then(sbs_constant).and_then(|value| to_param_value(&fallback, &value, 0)).unwrap_or(fallback)
            } else {
                exposed_default(
                    code,
                    child_element(input, "materialcraftDefault").or_else(|| child_element(input, "defaultValue")).and_then(sbs_constant).as_ref(),
                )
            };
            let connectable = child_value(input, "isConnectable") == Some("1");
            if image || (connectable && !element.has_tag_name("function")) {
                let mut metadata = port_metadata::read(input, &self.dependencies);
                metadata.widget =
                    materialcraft_core::ValueType::from_code(code as u32).and_then(|kind| super::parameter_widget::read_connectable(input, kind));
                if let Some(widget) = &metadata.widget {
                    widget.clamp_default(&mut default);
                }
                image_inputs.insert(
                    uid.to_owned(),
                    InputBridge {
                        identifier: id,
                        type_code: code as u32,
                        metadata: metadata.into(),
                        primary: image && !uid.is_empty() && primary == Some(uid),
                        default,
                        texts: input_texts(input),
                    },
                );
                continue;
            }

            let mut exposed = ExposedParameter::new(&id, default);
            exposed.label = child_element(input, "attributes").and_then(|a| child_value(a, "label")).unwrap_or(&id).into();
            exposed.group = child_value(input, "group").unwrap_or_default().into();
            exposed.connectable = connectable;
            super::parameter_widget::read(input, &mut exposed);
            exposed.clamp_default();
            exposed.user_data = child_element(input, "attributes").and_then(|a| child_value(a, "usertags")).unwrap_or_default().into();
            exposed.visible_if = child_value(input, "visibleIf").unwrap_or_default().to_string();
            if let Some(mut current) = child_element(input, "materialcraftValue")
                .and_then(sbs_constant)
                .and_then(|raw| to_param_value(&exposed.default, &raw, exposed.options.len()))
            {
                exposed.clamp_value(&mut current);
                graph.inputs.insert(exposed.id.clone(), current);
            }
            exposed_ids.insert(id);
            graph.exposed.push(exposed);
        }

        image_inputs
    }

    pub(super) fn read_wires(&mut self, graph: &mut Graph, comp_nodes: &[XmlNode], read_nodes: &HashMap<String, ReadNode>) -> Vec<Connection> {
        let name = graph.name.clone();
        let mut wires = Vec::new();

        for comp_node in comp_nodes {
            let Some(to) = child_value(*comp_node, "uid").and_then(|u| read_nodes.get(u)) else { continue };

            let mut known_ports = None;
            let mut placeholder_ports = Vec::new();
            for connection in child_element(*comp_node, "connections").into_iter().flat_map(|c| children_named(c, "connection")) {
                let sbs_input = child_value(connection, "identifier").unwrap_or("");
                let Some(from) = child_value(connection, "connRef").and_then(|u| read_nodes.get(u)) else {
                    self.warnings.add(format!("graph `{name}`: a wire from a node that is not in the file was dropped"));
                    continue;
                };

                let Some(from_port) = wire_source(from, child_value(connection, "connRefOutput"), &name, self.warnings) else { continue };

                let port = if graph.nodes.get(to.index).is_some_and(|node| node.input_values.contains_key(sbs_input))
                    && child_value(connection, "materialcraftNativeInput") != Some("1")
                {
                    Some(sbs_input.to_string())
                } else {
                    to.inputs
                        .get(sbs_input)
                        .cloned()
                        .or_else(|| graph.nodes.get(to.index).and_then(|node| super::image_input::read(&node.def, sbs_input)))
                };
                let to_port = match port {
                    Some(port) => port,
                    None if to.open_inputs => {
                        if let Some(node) = graph.nodes.get_mut(to.index) {
                            if let Some(instance) = &mut node.instance {
                                if sbs_input.is_empty() {
                                    self.warnings.add(format!("graph `{name}`: empty instance input identifier; wire was dropped"));
                                    continue;
                                }

                                let known =
                                    known_ports.get_or_insert_with(|| instance.inputs.iter().map(|p| p.identifier.clone()).collect::<HashSet<_>>());
                                if !known.contains(sbs_input) {
                                    known.insert(sbs_input.to_string());
                                    instance.inputs.push(materialcraft_core::GraphPort { identifier: sbs_input.into(), type_code: 1 });
                                }
                            } else {
                                placeholder_ports.push(sbs_input);
                            }
                        }

                        sbs_input.to_string()
                    }
                    None => {
                        let def = graph.nodes.get(to.index).map_or("", |n| n.def.as_str());
                        self.warnings.add(format!("graph `{name}`: `{def}` has no input `{sbs_input}`; its wire was dropped"));
                        continue;
                    }
                };

                if child_value(connection, "displayType") == Some("1")
                    && let Some(node) = graph.nodes.get_mut(to.index)
                    && node.def == "dot"
                {
                    node.portal.get_or_insert_with(Default::default).linked = true;
                }
                wires.push(Connection { from: from.id, from_port, to: to.id, to_port });
            }
            if !placeholder_ports.is_empty()
                && let Some(node) = graph.nodes.get_mut(to.index)
            {
                add_placeholder_inputs(node, &placeholder_ports);
            }
        }

        wires
    }

    pub(super) fn read_node(
        &mut self,
        graph: &mut Graph,
        comp_node: XmlNode<'_, 'text>,
        image_inputs: &HashMap<String, InputBridge>,
        outputs: &HashMap<String, OutputBridge>,
    ) -> ReadNode {
        let gpos = child_element(comp_node, "GUILayout").and_then(|l| child_value(l, "gpos")).map(parse_floats).unwrap_or_default();
        let pos = [gpos.first().copied().unwrap_or(0.0) - NODE_HALF_SIZE[0], gpos.get(1).copied().unwrap_or(0.0) - NODE_HALF_SIZE[1]];
        let output_uids: Vec<(String, bool)> = child_element(comp_node, "compOutputs")
            .into_iter()
            .flat_map(|o| children_named(o, "compOutput"))
            .map(|o| (child_value(o, "uid").unwrap_or("").to_string(), child_value(o, "comptype") == Some("2")))
            .collect();
        let all_outputs_to = |port: &str| output_uids.iter().map(|(uid, _)| (uid.clone(), port.to_string())).collect::<Vec<_>>();
        let text = self.text;

        let Some(implementation) = child_element(comp_node, "compImplementation").and_then(|i| i.children().find(|c| c.is_element())) else {
            let (id, index, node) = push_node(graph, MISSING_NODE, pos);
            if let Some(node) = node {
                fill_placeholder(node, "other", "empty node", "", None, &output_uids, None);
            }

            return ReadNode { id, index, inputs: HashMap::new(), outputs: Vec::new(), open_inputs: true };
        };

        let params = child_element(implementation, "parameters");
        match implementation.tag_name().name() {
            "compInputBridge" => {
                let entry = child_value(implementation, "entry").unwrap_or("");
                let input = image_inputs.get(entry);
                let identifier = input.map_or("input", |input| input.identifier.as_str());
                let code = input.map_or(1, |input| input.type_code);
                let definition = match code {
                    1 => "input_color",
                    2 => "input_grayscale",
                    _ => "input_value",
                };

                if matches!(code, 1 | 2)
                    && let Some(url) = string_parameter(implementation, "bitmapresourcepath")
                {
                    let resource = if url.is_empty() { None } else { self.resource_binding(url, &graph.name) };
                    super::preview_binding::read_resource(graph, identifier, resource);
                }
                let (id, index, node) = push_node(graph, definition, pos);
                if let Some(node) = node {
                    node.params.insert("identifier".into(), Value::Text(identifier.to_string()));
                    if let Some(input) = input {
                        port_metadata::apply(node, input.metadata.clone());
                        node.params.insert("default".into(), input.default.clone());
                        let [label, description, group, user_data] = input.texts.clone();
                        node.label = label;
                        for (name, text) in [("description", description), ("group", group), ("user_data", user_data)] {
                            if !text.is_empty() {
                                node.params.insert(name.into(), Value::Text(text));
                            }
                        }
                    } else {
                        node.params.insert("usage".into(), Value::Enum(ComponentUsage::ANY_INDEX));
                    }

                    node.base = read_base_params(params, self.warnings);
                }
                if input.is_some_and(|input| input.primary) {
                    graph.primary_input = Some(id);
                }

                ReadNode { id, index, inputs: HashMap::new(), outputs: all_outputs_to("output"), open_inputs: false }
            }
            "compOutputBridge" => {
                let output = child_value(implementation, "output").unwrap_or("");
                let output = outputs.get(output).cloned().unwrap_or_default();
                let (id, index, node) = push_node(graph, "output", pos);
                if let Some(node) = node {
                    node.base = read_base_params(params, self.warnings);
                    node.params.insert("identifier".into(), Value::Text(output.identifier));
                    port_metadata::apply(node, output.metadata);
                    for (name, position) in [("export_format", output.format), ("mipmaps", output.mipmaps)] {
                        if position != 0 {
                            node.params.insert(name.into(), Value::Enum(position));
                        }
                    }
                    let [label, description, group, user_data] = output.texts;
                    node.label = label;
                    for (name, text) in [("description", description), ("group", group), ("user_data", user_data)] {
                        if !text.is_empty() {
                            node.params.insert(name.into(), Value::Text(text));
                        }
                    }
                    if matches!(output.channels, 1 | 2) {
                        node.params.insert("color_mode".into(), Value::Bool(output.channels == 1));
                    }
                }

                let inputs = HashMap::from([("inputNodeOutput".to_string(), "input".to_string())]);
                ReadNode { id, index, inputs, outputs: Vec::new(), open_inputs: false }
            }
            "compFilter" => {
                let filter_name = child_value(implementation, "filter").unwrap_or("");
                let graph_name = graph.name.clone();
                match filter_by_sbs_name(filter_name).filter(|f| find(f.def).is_some()) {
                    Some(filter) => {
                        let (id, index, node) = push_node(graph, filter.def, pos);
                        if let Some(node) = node {
                            self.read_filter_params(node, filter, params, &graph_name);
                            if matches!(filter.def, "bitmap" | "svg")
                                && !node.params.contains_key("resource")
                                && let Some(reference) =
                                    child_value(implementation, "materialcraftUnresolvedResource").filter(|value| !value.is_empty())
                            {
                                self.warnings.add(format!("graph {graph_name}: unresolved image reference {reference}"));
                                node.params.insert("unresolved_resource".into(), Value::Text(reference.into()));
                            }
                            if filter.def == "text" && child_value(implementation, "materialcraftBuiltinFont") == Some("1") {
                                node.params.insert("fontdata".into(), Value::Text(materialcraft_nodes::atomic::BUILTIN_STROKE_FONT.into()));
                            }

                            // Preserve a declared color output even when the color switch is omitted
                            if let [(_, gray)] = output_uids.as_slice()
                                && find(filter.def).is_some_and(|definition| {
                                    matches!(definition.param("color_mode").map(|parameter| &parameter.default), Some(Value::Bool(_)))
                                })
                                && !node.params.contains_key("color_mode")
                                && !node.functions.contains_key("color_mode")
                                && !node.bindings.contains_key("color_mode")
                            {
                                node.params.insert("color_mode".into(), Value::Bool(!gray));
                            }
                            super::parameter_array::read(node, implementation, self.warnings);
                            node.base = read_base_params(params, self.warnings);
                            if filter.sbs == "pixelprocessor"
                                && !params
                                    .into_iter()
                                    .flat_map(|parameters| children_named(parameters, "parameter"))
                                    .any(|p| child_value(p, "name") == Some("format"))
                            {
                                // A processor defaults to its parent format, even with an image input
                                node.base.format = OutputFormat::U8;
                                node.base.format_mode = ParameterInheritance::RelativeToParent;
                            }
                            if filter.sbs == "fxmaps"
                                && let Some(pattern) =
                                    child_element(implementation, "paramsGraphs").and_then(|graphs| child_element(graphs, "paramsGraph"))
                            {
                                match super::pattern_graph::read(pattern, &mut self.pattern_function_nodes_left) {
                                    Ok(pattern) => {
                                        node.params.insert("pattern".into(), Value::PatternGraph(Box::new(pattern)));
                                    }
                                    Err(error) => self.warnings.add(format!("pattern graph: {error}")),
                                }
                            }
                        }

                        let inputs = filter.inputs.iter().map(|(sbs, port)| (sbs.to_string(), port.to_string())).collect();
                        ReadNode { id, index, inputs, outputs: all_outputs_to("output"), open_inputs: false }
                    }
                    None => {
                        let (id, index, node) = push_node(graph, MISSING_NODE, pos);
                        if let Some(node) = node {
                            fill_placeholder(node, "filter", filter_name, "", params.map(|p| &text[p.range()]), &output_uids, None);
                        }

                        ReadNode { id, index, inputs: HashMap::new(), outputs: placeholder_outputs(&output_uids, None), open_inputs: true }
                    }
                }
            }
            "compInstance" => self.read_instance(graph, implementation, pos, &output_uids),
            other => {
                let (id, index, node) = push_node(graph, MISSING_NODE, pos);
                if let Some(node) = node {
                    fill_placeholder(node, "other", other, "", None, &output_uids, None);
                }

                ReadNode { id, index, inputs: HashMap::new(), outputs: placeholder_outputs(&output_uids, None), open_inputs: true }
            }
        }
    }

    pub(super) fn read_instance(
        &mut self,
        graph: &mut Graph,
        implementation: XmlNode<'_, 'text>,
        pos: [f32; 2],
        output_uids: &[(String, bool)],
    ) -> ReadNode {
        let graph_name = graph.name.clone();
        let url = child_value(implementation, "path").unwrap_or("");
        let (mut path, dependency) = self.resolve_reference(url);
        let params = child_element(implementation, "parameters");
        let bridgings: Vec<(String, String)> = child_element(implementation, "outputBridgings")
            .into_iter()
            .flat_map(|b| children_named(b, "outputBridging"))
            .map(|b| (child_value(b, "uid").unwrap_or("").to_string(), child_value(b, "identifier").unwrap_or("output").to_string()))
            .collect();

        // A missing dependency declaration must not bind an external instance to an unrelated local graph
        let local = dependency.as_deref().map_or_else(|| !url.contains("dependency="), |file| file == SELF_DEPENDENCY);
        if local
            && !self.graph_names.contains(&path)
            && let Some(name) = path.rsplit('/').next()
            && let Some(Some(moved)) = self.unique_materials.get(name)
        {
            path.clone_from(moved);
        }
        let own_graph = local && self.graph_names.contains(&path);
        let external = dependency.as_deref().filter(|file| *file != SELF_DEPENDENCY && crate::project::package_path(file));
        if own_graph || external.is_some() {
            let (id, index, node) = push_node(graph, "graph_instance", pos);
            if let Some(node) = node {
                let interface = super::instance_interface::read(implementation);
                let has_interface = interface.is_some();
                let inputs = match interface.transpose() {
                    Ok(inputs) => inputs.unwrap_or_default(),
                    Err(error) => {
                        self.warnings.add(error);
                        Vec::new()
                    }
                };
                if own_graph {
                    node.params.insert("graph".into(), Value::Text(path.clone()));
                }
                if !own_graph || has_interface {
                    let comp_node = implementation.parent().and_then(|parent| parent.parent());
                    let types: HashMap<_, _> = comp_node
                        .and_then(|node| child_element(node, "compOutputs"))
                        .into_iter()
                        .flat_map(|outputs| children_named(outputs, "compOutput"))
                        .map(|output| {
                            (
                                child_value(output, "uid").unwrap_or(""),
                                child_value(output, "comptype").and_then(|code| code.parse().ok()).unwrap_or(1),
                            )
                        })
                        .collect();
                    node.instance = Some(materialcraft_core::GraphInstance {
                        label: String::new(),
                        defaults: Default::default(),
                        package: external.unwrap_or("").into(),
                        graph: path.clone(),
                        inputs,
                        outputs: bridgings
                            .iter()
                            .map(|(uid, identifier)| materialcraft_core::GraphPort {
                                identifier: identifier.clone(),
                                type_code: types.get(uid.as_str()).copied().unwrap_or(1),
                            })
                            .collect(),
                    });
                }
                let native =
                    params.into_iter().flat_map(|p| children_named(p, "parameter")).filter(|p| super::base_parameters::base_parameter(*p).is_none());
                let overrides = child_element(implementation, "materialcraftOverrides").into_iter().flat_map(|p| children_named(p, "parameter"));
                for param in native.chain(overrides) {
                    let name = child_value(param, "name").unwrap_or("");
                    if let Some(value) = child_element(param, "paramValue").and_then(sbs_constant).or_else(|| fallback(param)) {
                        node.params.insert(name.to_owned(), to_natural_value(&value));
                    }
                    self.read_driver(node, name, false, param, &graph_name);
                }
                node.base = read_base_params(params, self.warnings);
            }
            return ReadNode { id, index, inputs: HashMap::new(), outputs: bridgings, open_inputs: true };
        }

        let short_name = path.rsplit('/').next().unwrap_or(&path).to_string();
        let (id, index, node) = push_node(graph, MISSING_NODE, pos);
        if let Some(node) = node {
            let raw_params = params.map(|parameters| &self.text[parameters.range()]);
            fill_placeholder(node, "instance", &short_name, dependency.as_deref().unwrap_or(""), raw_params, output_uids, Some(&bridgings));
            node.params.insert("sbs_path".into(), Value::Text(path));
        }

        ReadNode { id, index, inputs: HashMap::new(), outputs: placeholder_outputs(output_uids, Some(&bridgings)), open_inputs: true }
    }

    pub(super) fn set_param(&mut self, node: &mut Node, id: &str, like: &Value, options: usize, param: XmlNode, graph_name: &str) {
        let Some(param_value) = child_element(param, "paramValue") else { return };

        if let Some(value) = sbs_constant(param_value).or_else(|| fallback(param)) {
            // Preserve selector bits until the cook can resolve them against connected image kinds
            if node.def == "channels_shuffle" && matches!(id, "red" | "green" | "blue" | "alpha") {
                node.params.insert(id.to_string(), Value::Enum(value.int(0) as u32));
            } else if let Some(value) = to_param_value(like, &value, options) {
                node.params.insert(id.to_string(), value);
            } else {
                self.warnings.add(format!("`{}`: parameter `{id}` has a value type that is not supported; the default is used", node.def));
            }
        }
        self.read_driver(node, id, matches!(like, Value::Function(_)), param, graph_name);
    }

    fn read_extra_drivers(&mut self, node: &mut Node, drivers: XmlNode, graph_name: &str) {
        for param in drivers.children().filter(XmlNode::is_element) {
            let key = child_value(param, "name").unwrap_or("");
            let extra = node.is_graph_port() && find(&node.def).and_then(|def| def.param(key)).is_some()
                || node.def == "grayscale_conversion" && matches!(key, "red" | "green" | "blue" | "alpha");
            if param.has_tag_name("binding")
                && (extra || node.def == "graph_instance")
                && let Some(input) = child_value(param, "input")
            {
                node.bindings.insert(key.to_owned(), input.to_owned());
            } else if extra && child_element(param, "paramValue").and_then(|value| child_element(value, "dynamicValue")).is_some() {
                self.read_driver(node, key, false, param, graph_name);
            } else {
                self.warnings.add(format!("graph `{graph_name}`: invalid {} driver `{key}`", node.def));
            }
        }
    }

    fn read_driver(&mut self, node: &mut Node, id: &str, processor: bool, param: XmlNode, graph_name: &str) {
        let Some(dynamic) = child_element(param, "paramValue").and_then(|value| child_element(value, "dynamicValue")) else { return };

        match function_graph::read(dynamic) {
            Ok(graph) if processor => {
                node.params.insert(id.to_string(), Value::Function(Box::new(graph)));
            }
            Ok(graph) => {
                node.functions.insert(id.to_string(), graph);
            }
            Err(error) => self.warnings.add(format!("graph `{graph_name}`: {} parameter `{id}`: {error}", node.def)),
        }
    }

    pub(super) fn read_filter_params(&mut self, node: &mut Node, filter: &FilterMap, params: Option<XmlNode>, graph_name: &str) {
        let Some(def) = find(filter.def) else { return };

        // Store omitted native values explicitly for imported node inspection and round trips
        if filter.sbs == "uniform" {
            node.params.insert("color".into(), Value::Color([0.0, 0.0, 0.0, 1.0]));
        }
        if filter.sbs == "normal" {
            node.params.insert("opengl".into(), Value::Bool(false));
            node.params.insert("height_alpha".into(), Value::Bool(true));
        }

        let filter_params: Vec<XmlNode> = params
            .into_iter()
            .flat_map(|p| children_named(p, "parameter"))
            .filter(|p| !BASE_PARAMS.contains(&child_value(*p, "name").unwrap_or("")))
            .collect();
        for param in &filter_params {
            let param_name = child_value(*param, "name").unwrap_or("");

            // Read the earlier writer's alias without emitting it alongside the native parameter
            let param_name = match (filter.sbs, param_name) {
                ("hsl", "luminance") => "luminosity",
                ("dyngradient", "position") => "coordinate",
                ("dyngradient", "orientation") => "uvselector",
                _ => param_name,
            };
            let value = child_element(*param, "paramValue").and_then(sbs_constant);

            if filter.sbs == "text"
                && param_name == "fontdata"
                && let Some(SbsValue::Text(url)) = &value
                && (url.starts_with("pkg://") || self.direct_resource_names.contains_key(url))
            {
                let name = self.resource_binding(url, graph_name).unwrap_or_else(|| url.clone());
                node.params.insert("fontdata".into(), Value::Text(name));
                continue;
            }

            if let Some(&(_, mc_name)) = filter.params.iter().find(|(sbs, _)| *sbs == param_name) {
                if filter.sbs == "grayscaleconversion" && mc_name == "weights" {
                    if let Some(weights) = value.or_else(|| fallback(*param)) {
                        for (i, channel) in ["red", "green", "blue", "alpha"].into_iter().enumerate() {
                            node.params.insert(channel.into(), Value::Float(weights.float(i)));
                        }
                    }
                    self.read_driver(node, mc_name, false, *param, graph_name);
                    continue;
                }
                let Some(param_def) = def.param(mc_name) else { continue };

                self.set_param(node, mc_name, &param_def.default, param_def.options.len(), *param, graph_name);
                continue;
            }

            match (filter.sbs, param_name, value) {
                ("bitmap", "bitmapresourcepath", Some(SbsValue::Text(url))) | ("svg", "vectorresourcepath", Some(SbsValue::Text(url))) => {
                    if let Some(name) = self.resource_binding(&url, graph_name) {
                        node.params.insert("resource".into(), Value::Text(name));
                    } else if !url.is_empty() {
                        // An unresolved URL is not an identifier in this package. Keep it
                        // visible for repair without binding a same-named local image.
                        node.params.insert("unresolved_resource".into(), Value::Text(url));
                    }
                }
                _ if HANDLED_PARAMS.contains(&(filter.sbs, param_name)) => {}
                _ => self.warnings.add(format!("`{}`: SBS parameter `{param_name}` is not supported yet and was ignored", filter.def)),
            }
        }
    }

    pub(super) fn resource_name(&self, url: &str) -> Option<&String> {
        if let Some(name) = self.direct_resource_names.get(url) {
            return Some(name);
        }

        let dependency_uid = url.split_once('?').and_then(|(_, query)| query.split('&').find_map(|part| part.strip_prefix("dependency=")));
        if dependency_uid.is_some_and(|uid| !self.dependencies.contains_key(uid)) {
            return None;
        }

        let (path, dependency) = self.resolve_reference(url);
        match dependency.filter(|file| file != SELF_DEPENDENCY) {
            Some(file) => self.external_resource_names.get(&(file, path)),
            None => self.resource_names.get(&path),
        }
    }

    fn resource_binding(&mut self, url: &str, graph_name: &str) -> Option<String> {
        if let Some(name) = self.resource_name(url) {
            return Some(name.clone());
        }

        let dependency_uid = url.split_once('?').and_then(|(_, query)| query.split('&').find_map(|part| part.strip_prefix("dependency=")));
        if let Some(uid) = dependency_uid.filter(|uid| !self.dependencies.contains_key(*uid)) {
            self.warnings.add(format!("graph `{graph_name}`: resource reference has unknown dependency `{uid}`"));
        } else {
            let (path, _) = self.resolve_reference(url);
            self.warnings.add(format!("graph `{graph_name}`: Node uses resource `{path}`, which is not in the package"));
        }

        None
    }
}

pub(super) fn unique_name(taken: &mut HashSet<String>, base: &str) -> String {
    if taken.insert(base.to_string()) {
        return base.to_string();
    }

    (1..).map(|i| format!("{base}_{i}")).find(|name| taken.insert(name.clone())).unwrap_or_else(|| base.to_string())
}

pub(super) fn push_node<'g>(graph: &'g mut Graph, def: &str, pos: [f32; 2]) -> (NodeId, usize, Option<&'g mut Node>) {
    let id = graph.add_node(def, pos);
    let index = graph.nodes.len() - 1;
    (id, index, graph.nodes.last_mut())
}

fn read_parent_size(graph: &mut Graph, raw: Option<&str>, warnings: &mut Warnings) {
    if let Some((width, height)) = raw.and_then(|value| value.split_once('x')) {
        let parsed = [width, height].map(|side| side.trim().parse::<i64>());
        let allowed = i64::from(MIN_SIZE_LOG2)..=i64::from(MAX_SIZE_LOG2);
        let valid = parsed.iter().all(|side| side.as_ref().is_ok_and(|side| allowed.contains(side)));
        graph.size = parsed.map(|side| side.unwrap_or(10).clamp(*allowed.start(), *allowed.end()) as u32);
        if valid {
            return;
        }
    }
    warnings.add(format!("graph `{}` has an invalid defaultParentSize", graph.name));
}

fn wire_source(from: &ReadNode, uid: Option<&str>, graph: &str, warnings: &mut Warnings) -> Option<String> {
    let exact = from.outputs.iter().find(|(output, _)| output == uid.unwrap_or_default());
    if exact.is_none()
        && let Some(uid) = uid
    {
        warnings.add(format!("graph `{graph}`: connRefOutput `{uid}` does not match a source output"));
    } else if from.outputs.is_empty() {
        warnings.add(format!("graph `{graph}`: a wire from a node with no outputs was dropped"));
    }
    exact.or(from.outputs.first()).map(|(_, port)| port.clone())
}

/// Join the graph output declaration to its export settings by UID.
pub(super) fn read_graph_outputs(element: XmlNode, dependencies: &HashMap<String, String>) -> HashMap<String, OutputBridge> {
    // User data, export format and mipmaps live with the output's root entry, matched by the output's uid
    let entries: HashMap<&str, XmlNode> = child_element(element, "root")
        .and_then(|root| child_element(root, "rootOutputs"))
        .into_iter()
        .flat_map(|outputs| children_named(outputs, "rootOutput"))
        .filter_map(|entry| Some((child_value(entry, "output")?, entry)))
        .collect();
    let mut outputs = HashMap::new();
    for output in child_element(element, "graphOutputs").into_iter().flat_map(|o| children_named(o, "graphoutput")) {
        let identifier = child_value(output, "identifier").unwrap_or("output").to_string();
        let metadata = port_metadata::read(output, dependencies);
        let channels = child_value(output, "channels").and_then(|value| value.parse().ok()).unwrap_or(1);
        let uid = child_value(output, "uid").unwrap_or("");
        let description = child_element(output, "attributes").and_then(|attributes| child_value(attributes, "description")).unwrap_or("");
        let group = child_value(output, "group").unwrap_or("");
        let entry = entries.get(uid);
        let user_data = entry.and_then(|entry| child_value(*entry, "usertag")).unwrap_or("");
        let number = |name| entry.and_then(|entry| child_value(*entry, name)).and_then(|value| value.parse::<u32>().ok()).unwrap_or(0);
        let format_code = number("format");
        let format = materialcraft_nodes::atomic::EXPORT_FORMAT_CODES.iter().position(|code| *code == format_code).unwrap_or(0) as u32;
        let mipmaps = number("mipmaps").min(15);
        let label = child_element(output, "attributes").and_then(|attributes| child_value(attributes, "label")).unwrap_or("");
        let texts = [label, description, group, user_data].map(str::to_owned);
        outputs.insert(uid.to_string(), OutputBridge { identifier, metadata: metadata.into(), channels, texts, format, mipmaps });
    }

    outputs
}

/// Read both bare identifiers and the expression spelling that older `.mcraft` files have.
fn graph_type(value: &str) -> &str {
    value.strip_prefix("string(\"").and_then(|inner| inner.strip_suffix("\")")).unwrap_or(value)
}

/// An image input's label, description, group and user data (`usertags`).
fn input_texts(input: XmlNode) -> [String; 4] {
    let attribute = |name| child_element(input, "attributes").and_then(|attributes| child_value(attributes, name)).unwrap_or("").to_string();
    [attribute("label"), attribute("description"), child_value(input, "group").unwrap_or("").to_string(), attribute("usertags")]
}
