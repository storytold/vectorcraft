use super::{Arc, BTreeMap, BTreeSet, Graph, GraphInstance, GraphPort, Package, UsedGraphs, Value, link};
use materialcraft_core::{ExposedParameter, FunctionGraph};

fn call(package: &str, graph: &str) -> GraphInstance {
    GraphInstance {
        label: String::new(),
        package: package.into(),
        graph: graph.into(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        defaults: BTreeMap::new(),
    }
}

/// A function graph that adds the results of two calls of another one.
fn calls_twice(name: &str, package: &str, called: &str) -> Graph {
    let mut function = FunctionGraph::default();
    let calls = [0, 1].map(|index| {
        let id = function.add("instance", &[], None);
        function.nodes[index].instance = Some(call(package, called));
        id
    });
    function.output = Some(function.add("add", &calls, None));
    let mut graph = Graph::new(name);
    graph.function = Some(function);
    graph
}

fn constant(name: &str, value: f32) -> Graph {
    let mut graph = Graph::new(name);
    graph.function = Some(FunctionGraph::constant(Value::Float(value)));
    graph
}

fn body(graph: &Graph) -> Result<&FunctionGraph, &String> {
    graph.function.as_ref().unwrap().nodes[0].source.as_ref().unwrap().as_ref().map(AsRef::as_ref)
}

fn link_all(package: &mut Package, canceled: bool) -> bool {
    let dependencies = package.dependencies.iter().map(|(path, source)| (path.clone(), source.graphs.len()));
    let used = dependencies.chain([(String::new(), package.graphs.len())]).map(|(path, graphs)| (path, (0..graphs).collect())).collect();
    link(package, &used, 8, &|| canceled)
}

#[test]
fn calls_get_their_bodies_in_the_file_and_in_the_packages_it_depends_on() {
    let mut library = Package::new("library");
    library.graphs.extend([constant("Quarter", 0.25), calls_twice("Half", "", "Quarter")]);
    let mut package = Package::new("file");
    package.graphs.extend([calls_twice("One", "library", "Half"), calls_twice("Lost", "elsewhere", "Half"), calls_twice("Loop", "", "Loop")]);
    package.dependencies.insert("library".into(), Arc::new(library));

    assert!(link_all(&mut package, false));

    assert_eq!(body(&package.graphs[0]).unwrap().nodes.len(), 3);
    assert!(body(&package.dependencies["library"].graphs[1]).is_ok());
    assert!(body(&package.graphs[1]).unwrap_err().contains("Missing source file"));
    let looped = body(&package.graphs[2]).unwrap();
    assert!(looped.nodes[0].source.as_ref().unwrap().as_ref().unwrap_err().contains("cycle"));
}

#[test]
fn an_instance_takes_the_ports_and_the_defaults_of_its_graph() {
    let mut used = Graph::new("Used");
    let output = used.add_node("output", [0.0; 2]);
    used.node_mut(output).unwrap().params.insert("identifier".into(), Value::Text("height".into()));
    used.exposed.push(ExposedParameter::new("amount", Value::Float(0.75)));
    let mut user = Graph::new("User");
    let instance = user.add_node("graph_instance", [0.0; 2]);
    user.node_mut(instance).unwrap().params.insert("graph".into(), Value::Text("Used".into()));
    let mut package = Package::new("file");
    package.graphs.extend([used, user]);

    assert!(link_all(&mut package, false));

    let linked = package.graphs[1].node(instance).unwrap().instance.as_ref().unwrap();
    assert_eq!(linked.outputs.iter().map(|port| port.identifier.as_str()).collect::<Vec<_>>(), ["height"]);
    assert_eq!(linked.defaults["amount"], Value::Float(0.75));
}

#[test]
fn a_cancel_stops_before_the_next_package() {
    let mut package = Package::new("file");
    package.graphs.push(calls_twice("One", "", "Two"));
    assert!(!link_all(&mut package, true));
    assert!(package.graphs[0].function.as_ref().unwrap().nodes[0].source.is_none());
}

#[test]
fn a_graph_that_is_not_used_stays_unlinked() {
    let mut package = Package::new("file");
    package.graphs.extend([constant("Quarter", 0.25), calls_twice("Half", "", "Quarter"), calls_twice("Other", "", "Half")]);
    assert!(link(&mut package, &UsedGraphs::from([(String::new(), BTreeSet::from([0, 1]))]), 8, &|| false));
    assert!(body(&package.graphs[1]).is_ok());
    assert!(package.graphs[2].function.as_ref().unwrap().nodes[0].source.is_none());
}

#[test]
fn linking_keeps_only_removed_ports_that_are_still_connected() {
    let mut source = Graph::new("Source");
    let output = source.add_node("output", [0.0; 2]);
    source.node_mut(output).unwrap().params.insert("identifier".into(), Value::Text("current".into()));
    let mut user = Graph::new("User");
    let instance = user.add_node("graph_instance", [0.0; 2]);
    let mut old = call("", "Source");
    old.outputs = ["wired", "unused"].map(|identifier| GraphPort { identifier: identifier.into(), type_code: 2 }).into();
    user.node_mut(instance).unwrap().instance = Some(old);
    let target = user.add_node("output", [0.0; 2]);
    user.connect(instance, "wired", target, "input").unwrap();
    let mut package = Package::new("file");
    package.graphs.extend([source, user]);

    assert!(link_all(&mut package, false));

    let user = &package.graphs[1];
    let linked = user.node(instance).unwrap().instance.as_ref().unwrap();
    assert_eq!(linked.outputs.iter().map(|port| (port.identifier.as_str(), port.type_code)).collect::<Vec<_>>(), [("current", 2), ("wired", 2)]);
    assert_eq!(user.input_of(target, "input").map(|wire| wire.from_port.as_str()), Some("wired"));
}

#[test]
fn an_interface_resolves_many_outputs_of_shared_pass_through_chains() {
    use materialcraft_core::{Connection, ValueType};

    let mut graph = Graph::new("Shared");
    let mut expected = Vec::new();
    for (input, type_code) in [("input_value", ValueType::Float3 as u32), ("input_color", 1)] {
        let mut source = graph.add_node(input, [0.0; 2]);
        if input == "input_value" {
            graph.nodes.last_mut().unwrap().params.insert("default".into(), Value::Float3([0.25, 0.5, 0.75]));
        }
        for _ in 0..4096 {
            let id = graph.add_node("dot", [0.0; 2]);
            graph.connections.push(Connection { from: source, from_port: "output".into(), to: id, to_port: "input".into() });
            source = id;
        }
        for index in 0..3000 {
            let id = graph.add_node("output", [0.0; 2]);
            let identifier = format!("{input}{index}");
            graph.nodes.last_mut().unwrap().params.insert("identifier".into(), Value::Text(identifier.clone()));
            graph.connections.push(Connection { from: source, from_port: "output".into(), to: id, to_port: "input".into() });
            expected.push(GraphPort { identifier, type_code });
        }
    }

    let interface = super::Interface::new(&graph);
    assert_eq!(
        interface.inputs.iter().map(|port| (port.identifier.as_str(), port.type_code)).collect::<Vec<_>>(),
        [("input", ValueType::Float3 as u32), ("input", 1)]
    );
    assert_eq!(interface.outputs, expected);
}
