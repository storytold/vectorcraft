use materialcraft_core::{PatternGraph, PatternNode, PatternNodeKind, Value};
use roxmltree::Node as XmlNode;
use std::collections::BTreeMap;

use super::function_graph;
use super::sbs_value::{sbs_constant, to_natural_value};
use super::xml::{child_element, child_value, children_named, parse_floats};

/// The values and functions of each `paramsGraphData` element, by its uid and the parameter's name.
type PatternData<'a> = BTreeMap<&'a str, ParameterRecord>;

struct ParameterRecord {
    parameters: BTreeMap<String, Value>,
    function_nodes: usize,
}

fn read_data<'a>(element: XmlNode<'a, '_>) -> Result<PatternData<'a>, String> {
    let mut data = BTreeMap::new();
    for element in child_element(element, "paramsGraphDatas").into_iter().flat_map(|data| children_named(data, "paramsGraphData")) {
        let uid = child_value(element, "uid").ok_or("pattern data has no uid")?;
        let mut parameters = BTreeMap::new();
        for parameter in child_element(element, "parameters").into_iter().flat_map(|parameters| children_named(parameters, "parameter")) {
            let name = child_value(parameter, "name").ok_or("pattern parameter has no name")?;
            let value = child_element(parameter, "paramValue").ok_or("pattern parameter has no value")?;
            let value = match child_element(value, "dynamicValue") {
                Some(function) => Value::Function(Box::new(function_graph::read(function)?)),
                None => to_natural_value(&sbs_constant(value).ok_or("invalid pattern parameter value")?),
            };

            parameters.insert(name.to_string(), value);
        }
        let function_nodes = parameters
            .values()
            .filter_map(|value| match value {
                Value::Function(function) => Some(function.nodes.len()),
                _ => None,
            })
            .sum();
        if data.insert(uid, ParameterRecord { parameters, function_nodes }).is_some() {
            return Err("duplicate pattern data uid".into());
        }
    }
    Ok(data)
}

pub(super) fn read(element: XmlNode<'_, '_>, function_nodes_left: &mut usize) -> Result<PatternGraph, String> {
    let data = read_data(element)?;
    let mut graph =
        PatternGraph { root: child_value(element, "rootnode").and_then(|id| id.parse().ok()), nodes: Vec::new(), annotations: Default::default() };
    for element in child_element(element, "paramsGraphNodes").into_iter().flat_map(|nodes| children_named(nodes, "paramsGraphNode")) {
        let id = child_value(element, "uid").and_then(|id| id.parse().ok()).ok_or("invalid pattern node uid")?;
        let kind = PatternNodeKind::ALL
            .into_iter()
            .find(|kind| Some(kind.native_id()) == child_value(element, "type"))
            .ok_or("unknown pattern node type")?;
        let mut children = vec![None; kind.child_count()];
        for connection in child_element(element, "connections").into_iter().flat_map(|connections| children_named(connections, "connection")) {
            let identifier = child_value(connection, "identifier").ok_or("missing pattern child port")?;
            let slot = (0..kind.child_count()).find(|slot| kind.child_port(*slot) == Some(identifier)).ok_or("invalid pattern child slot")?;
            let child = child_value(connection, "connRef").and_then(|id| id.parse().ok()).ok_or("invalid pattern child uid")?;
            if children.get_mut(slot).ok_or("invalid pattern child slot")?.replace(child).is_some() {
                return Err("duplicate pattern connection".into());
            }
        }

        let parameters = child_value(element, "data").and_then(|uid| data.get(uid));
        let parameters = match parameters {
            Some(record) => {
                *function_nodes_left =
                    function_nodes_left.checked_sub(record.function_nodes).ok_or("cloned pattern functions exceed the document node limit")?;
                record.parameters.clone()
            }
            None if kind == PatternNodeKind::Dot => BTreeMap::new(),
            None => return Err("missing pattern data".into()),
        };
        let position = child_element(element, "GUILayout").and_then(|layout| child_value(layout, "gpos")).map(parse_floats).unwrap_or_default();
        graph.nodes.push(PatternNode {
            id,
            kind,
            children,
            parameters,
            position: [position.first().copied().unwrap_or(0.0), position.get(1).copied().unwrap_or(0.0)],
        });
    }
    graph.validate()?;
    Ok(graph)
}
