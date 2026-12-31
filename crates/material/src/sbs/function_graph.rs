use super::sbs_value::{sbs_constant, sbs_constant_element, to_natural_value};
use super::xml::{child_element, child_value, children_named, parse_floats};
use materialcraft_core::{FunctionGraph, FunctionNode, Value};
use materialcraft_nodes::function;
use roxmltree::Node as XmlNode;
use std::collections::BTreeSet;

pub(super) fn read(element: XmlNode<'_, '_>) -> Result<FunctionGraph, String> {
    let mut graph = FunctionGraph {
        output: child_value(element, "rootnode").and_then(|value| value.parse().ok()),
        nodes: Vec::new(),
        annotations: Default::default(),
    };
    let mut ids = BTreeSet::new();
    for element in child_element(element, "paramNodes").into_iter().flat_map(|nodes| children_named(nodes, "paramNode")) {
        let id = child_value(element, "uid").and_then(|value| value.parse().ok()).ok_or("function node has no valid uid")?;
        if !ids.insert(id) {
            return Err(format!("duplicate function uid {id}"));
        }

        let op = child_value(element, "function").ok_or("function node has no operation")?;
        let value = child_element(element, "funcDatas")
            .into_iter()
            .flat_map(|data| children_named(data, "funcData"))
            .find(|data| child_value(*data, "name") == Some(op))
            .and_then(|data| {
                data.children().filter(|child| child.is_element()).find_map(|child| sbs_constant_element(child).or_else(|| sbs_constant(child)))
            })
            .map(|value| to_natural_value(&value));
        let type_code = child_value(element, "type").and_then(|value| value.parse().ok()).unwrap_or(0);
        let mut instance = if op == "instance" { Some(super::function_instance::read(element, value.as_ref(), type_code)?) } else { None };
        let mut missing = instance.is_none() && function::definition(op).is_none();
        let mut names: Vec<String> = if let Some(instance) = &instance {
            instance.inputs.iter().map(|port| port.identifier.clone()).collect()
        } else {
            function::definition(op).into_iter().flat_map(|definition| definition.inputs.iter().map(|name| (*name).into())).collect()
        };
        let mut inputs = vec![None; names.len()];
        for connection in child_element(element, "connections").into_iter().flat_map(|connections| children_named(connections, "connection")) {
            let port = child_value(connection, "identifier").unwrap_or("");
            let index = if let Some(index) = names.iter().position(|name| name == port) {
                index
            } else {
                if let Some(instance) = &mut instance {
                    instance.inputs.push(materialcraft_core::GraphPort { identifier: port.into(), type_code: 0 });
                } else {
                    // A newer connector contract must remain editable without running the older operation
                    missing = true;
                }
                names.push(port.into());
                inputs.push(None);
                names.len() - 1
            };
            let source = child_value(connection, "connRef").and_then(|value| value.parse().ok()).ok_or("invalid function connection")?;
            let input = inputs.get_mut(index).ok_or("invalid input index")?;
            if input.replace(source).is_some() {
                return Err(format!("{op}: duplicate input `{port}`"));
            }
        }

        let position = child_element(element, "GUILayout").and_then(|layout| child_value(layout, "gpos")).map(parse_floats).unwrap_or_default();
        let portal = (op == "passthrough")
            .then(|| {
                let name = child_value(element, "userId").unwrap_or_default();
                let linked = child_element(element, "connections")
                    .into_iter()
                    .flat_map(|c| children_named(c, "connection"))
                    .any(|c| child_value(c, "displayType") == Some("1"));
                (!name.is_empty() || linked).then(|| Box::new(materialcraft_core::DotPortal { name: name.into(), linked }))
            })
            .flatten();
        graph.nodes.push(FunctionNode {
            portal,
            missing: missing.then_some(names),
            missing_data: if missing {
                child_element(element, "funcDatas").map(|data| element.document().input_text()[data.range()].to_string()).unwrap_or_default()
            } else {
                String::new()
            },
            instance,
            source: None,
            id,
            op: op.into(),
            inputs,
            type_code,
            value: if op == "instance" { None } else { value.or_else(|| native_default(op)) },
            pos: [position.first().copied().unwrap_or(0.0), position.get(1).copied().unwrap_or(0.0)],
        });
    }

    if graph.output.is_some_and(|id| !ids.contains(&id)) {
        return Err("function result references a missing node".into());
    }

    if graph.nodes.iter().flat_map(|node| node.inputs.iter().flatten()).any(|id| !ids.contains(id)) {
        return Err("function connection references a missing node".into());
    }

    // Earlier files may designate a Dot; keep the graph editable without promoting another node
    if graph.output.and_then(|id| graph.node(id)).is_some_and(|node| node.missing.is_none() && !function::can_be_output(&node.op)) {
        graph.output = None;
    }

    Ok(graph)
}

fn native_default(op: &str) -> Option<Value> {
    Some(match op {
        "const_float1" => Value::Float(0.0),
        "const_float4" => Value::Float4([0.0; 4]),
        _ => return function::default_value(op),
    })
}
