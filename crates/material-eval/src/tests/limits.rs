use super::*;
use std::sync::atomic::{AtomicBool, AtomicU64};

/// A constant that levels adjust, over a bitmap. The bitmap is decoded after the constant is drawn.
fn bitmap_blend() -> (Package, NodeId, NodeId) {
    let mut graph = Graph::new("Blend");
    graph.size = [3; 2];
    let bitmap = graph.add_node("bitmap", [0.0; 2]);
    graph.node_mut(bitmap).unwrap().params.insert("resource".into(), Value::Text("stop".into()));
    let source = graph.add_node("uniform", [0.0; 2]);
    let levels = graph.add_node("levels", [0.0; 2]);
    let blend = graph.add_node("blend", [0.0; 2]);
    let output = graph.add_node("output", [0.0; 2]);
    graph.connect(source, "output", levels, "input").unwrap();
    graph.connect(levels, "output", blend, "foreground").unwrap();
    graph.connect(bitmap, "output", blend, "background").unwrap();
    graph.connect(blend, "output", output, "input").unwrap();
    let mut package = Package::new("Blend");
    package.graphs.push(graph);
    (package, source, output)
}

#[test]
fn a_canceled_cook_keeps_the_finished_nodes_for_the_next_one() {
    let (package, source, output) = bitmap_blend();
    let stop = AtomicBool::new(false);
    let stopping = |_: &str| {
        stop.store(true, Ordering::Relaxed);
        Some(Image::filled(8, 8, Kind::Color, [0.5; 4]))
    };
    let cache = Mutex::new(Cache::default());
    let canceled = cook(&package, 0, &Options { cancel: Some(&stop), ..Options::new(&stopping) }, &cache);
    assert!(canceled.canceled);
    assert!(canceled.nodes.contains_key(&source) && !canceled.nodes.contains_key(&output));

    let decode = |_: &str| Some(Image::filled(8, 8, Kind::Color, [0.5; 4]));
    let retry = cook(&package, 0, &Options::new(&decode), &cache);
    assert!(retry.nodes[&source].cached && !retry.nodes[&output].cached);
    let fresh = cook(&package, 0, &Options::new(&decode), &Mutex::new(Cache::new(0)));
    assert_eq!(retry.image(output, 0).unwrap(), fresh.image(output, 0).unwrap());
}

#[test]
fn a_canceled_nested_cook_ends_the_outer_one() {
    let (mut package, ..) = bitmap_blend();
    let (parent, instance) = instancing("Parent", "Blend");
    package.graphs.push(parent);
    let stop = AtomicBool::new(false);
    let stopping = |_: &str| {
        stop.store(true, Ordering::Relaxed);
        Some(Image::filled(8, 8, Kind::Color, [0.5; 4]))
    };
    let cooked = cook(&package, 1, &Options { cancel: Some(&stop), ..Options::new(&stopping) }, &Mutex::new(Cache::default()));
    assert!(cooked.canceled && !cooked.nodes.contains_key(&instance));
}

#[test]
fn a_cook_stops_drawing_at_its_pixel_limit_in_nested_graphs_too() {
    let (mut package, ..) = sample();
    package.graphs[0].size = [3; 2];
    let (mut parent, instance) = instancing("Parent", "g");
    parent.size = [3; 2];
    package.graphs.push(parent);
    let cook = |index, limit| {
        let pixels = AtomicU64::new(limit);
        let options = Options { pixels: Some(&pixels), ..Options::new(&no_res) };
        let cooked = cook(&package, index, &options, &Mutex::new(Cache::new(0)));
        (cooked, pixels.into_inner())
    };

    // Three nodes of 8 by 8 pixels
    let (exact, left) = cook(0, 3 * 64);
    assert_eq!(exact.nodes.len(), 3);
    assert!(exact.nodes.values().all(|node| node.error.is_none()));
    assert_eq!(left, 0);
    let (short, _) = cook(0, 3 * 64 - 1);
    assert!(short.nodes.values().any(|node| node.error.as_deref() == Some(TOO_MANY_PIXELS)));

    let (nested, _) = cook(1, 3 * 64 - 1);
    let error = nested.nodes[&instance].error.as_deref().unwrap_or_default();
    assert!(error.contains(TOO_MANY_PIXELS), "{error}");
}

#[test]
fn a_disabled_instance_counts_the_empty_image_it_draws() {
    let (mut package, ..) = sample();
    let (mut parent, instance) = instancing("Parent", "g");
    parent.size = [3; 2];
    parent.node_mut(instance).unwrap().disabled = true;
    package.graphs.push(parent);
    let pixels = AtomicU64::new(63);
    let options = Options { pixels: Some(&pixels), ..Options::new(&no_res) };
    let cooked = cook(&package, 1, &options, &Mutex::new(Cache::new(0)));
    assert_eq!(cooked.nodes[&instance].error.as_deref(), Some(TOO_MANY_PIXELS));
}

#[test]
fn value_nodes_charge_pixels_only_when_disabled() {
    let mut graph = Graph::new("Values");
    graph.size = [3; 2];
    let input = graph.add_node("input_value", [0.0; 2]);
    let processor = graph.add_node("value_processor", [0.0; 2]);
    let value = Value::Float(0.25);
    graph.node_mut(input).unwrap().params.insert("default".into(), value.clone());
    let function = materialcraft_core::FunctionGraph::constant(value.clone());
    graph.node_mut(processor).unwrap().params.insert("function".into(), Value::Function(Box::new(function)));
    let mut package = Package::new("Values");
    package.graphs.push(graph);
    let pixels = AtomicU64::new(0);
    let options = Options { pixels: Some(&pixels), ..Options::new(&no_res) };
    let cache = Mutex::new(Cache::new(0));

    let enabled = cook(&package, 0, &options, &cache);
    for node in [input, processor] {
        assert_eq!(enabled.value(node, 0), Some(&value));
        package.graphs[0].node_mut(node).unwrap().disabled = true;
    }
    let disabled = cook(&package, 0, &options, &cache);
    for node in [input, processor] {
        assert_eq!(disabled.nodes[&node].error.as_deref(), Some(TOO_MANY_PIXELS));
    }
}

#[test]
fn a_cached_result_does_not_count_against_the_pixel_limit() {
    let (package, _, _, output) = sample();
    let cache = Mutex::new(Cache::default());
    let first = cook(&package, 0, &Options::new(&no_res), &cache);
    let pixels = AtomicU64::new(0);
    let again = cook(&package, 0, &Options { pixels: Some(&pixels), ..Options::new(&no_res) }, &cache);
    assert_eq!(again.image(output, 0).unwrap(), first.image(output, 0).unwrap());
}

#[test]
fn instances_deeper_than_the_limit_fail() {
    let mut package = Package::new("Deep");
    let levels = MAX_DEPTH as usize + 2;
    let mut leaf = Graph::new("g0");
    leaf.size = [0; 2];
    let source = leaf.add_node("uniform", [0.0; 2]);
    let output = leaf.add_node("output", [0.0; 2]);
    leaf.connect(source, "output", output, "input").unwrap();
    package.graphs.push(leaf);
    for level in 1..levels {
        let (mut graph, _) = instancing(&format!("g{level}"), &format!("g{}", level - 1));
        graph.size = [0; 2];
        package.graphs.push(graph);
    }
    let failed = |root: usize| {
        let cooked = cook(&package, root, &Options::new(&no_res), &Mutex::new(Cache::new(0)));
        cooked.nodes.values().filter_map(|node| node.error.clone()).collect::<Vec<_>>()
    };
    assert_eq!(failed(levels - 2), Vec::<String>::new());
    assert!(failed(levels - 1).iter().any(|error| error.contains(TOO_DEEP)));
}
