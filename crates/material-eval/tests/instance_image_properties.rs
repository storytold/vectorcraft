use materialcraft_core::{FunctionGraph, Graph, OutputFormat, Package, ParameterInheritance, Value};
use std::sync::Mutex;
use vectorcraft_material_eval::{Cache, Options, cook};

#[test]
fn instance_cache_respects_each_callers_ordered_ports_and_missing_outputs() {
    use materialcraft_core::{GraphInstance, GraphPort};
    let mut child = Graph::new("Fields");
    for (name, channel) in [("low", 0.25), ("high", 0.75)] {
        let value = child.add_node("uniform", [0.0; 2]);
        let node = child.node_mut(value).unwrap();
        node.params.insert("color_mode".into(), Value::Bool(false));
        node.params.insert("color".into(), Value::Color([channel; 4]));
        let output = child.add_node("output", [0.0; 2]);
        child.node_mut(output).unwrap().params.insert("identifier".into(), Value::Text(name.into()));
        child.connect(value, "output", output, "input").unwrap();
    }
    let mut parent = Graph::new("Callers");
    let mut instance = |names: [&str; 2]| {
        let id = parent.add_node("graph_instance", [0.0; 2]);
        parent.node_mut(id).unwrap().instance = Some(GraphInstance {
            label: String::new(),
            package: String::new(),
            graph: child.name.clone(),
            inputs: Vec::new(),
            outputs: names.map(|name| GraphPort { identifier: name.into(), type_code: 2 }).into(),
            defaults: Default::default(),
        });
        id
    };
    let forward = instance(["low", "high"]);
    let reverse = instance(["high", "low"]);
    let invalid = instance(["low", "missing"]);
    let mut package = Package::new("Different call sites");
    package.graphs.extend([parent, child]);
    let mut options = Options::new(&|_| None);
    options.max_size = Some(16);
    let cache = Mutex::new(Cache::default());
    for _ in 0..2 {
        let result = cook(&package, 0, &options, &cache);
        let sample = |id, port| result.image(id, port).unwrap().get(0, 0, false)[0];
        assert!(sample(forward, 0) < sample(forward, 1));
        assert_eq!(sample(reverse, 0), sample(forward, 1));
        assert_eq!(sample(reverse, 1), sample(forward, 0));
        assert!(result.nodes[&invalid].error.as_deref().is_some_and(|error| error.contains("missing")));
    }
}

#[test]
fn moving_a_node_in_a_linked_source_preserves_the_callers_cache_until_pixels_change() {
    let mut child = Graph::new("Color");
    let source = child.add_node("uniform", [0.0; 2]);
    let output = child.add_node("output", [256.0, 0.0]);
    child.connect(source, "output", output, "input").unwrap();
    let mut parent = Graph::new("Caller");
    let instance = parent.add_node("graph_instance", [0.0; 2]);
    parent.node_mut(instance).unwrap().params.insert("graph".into(), Value::Text(child.name.clone()));
    let mut package = Package::new("Linked edit");
    package.graphs.extend([parent, child]);
    let mut options = Options::new(&|_| None);
    options.max_size = Some(16);
    let cache = Mutex::new(Cache::default());
    let first = cook(&package, 0, &options, &cache);
    let node = package.graphs[1].node_mut(source).unwrap();
    node.pos[1] += 100.0;
    let moved = cook(&package, 0, &options, &cache);
    assert!(moved.nodes[&instance].cached);
    assert_eq!(moved.image(instance, 0).unwrap().data(), first.image(instance, 0).unwrap().data());
    package.graphs[1].node_mut(source).unwrap().params.insert("color".into(), Value::Color([0.3; 4]));
    let edited = cook(&package, 0, &options, &cache);
    assert!(!edited.nodes[&instance].cached);
    assert_ne!(edited.image(instance, 0).unwrap().data(), first.image(instance, 0).unwrap().data());
}

#[test]
fn cached_instances_follow_caps_on_absolute_child_outputs() {
    let mut parent = Graph::new("Caller");
    parent.size = [2; 2];
    let mut child = Graph::new("Large output");
    let source = child.add_node("uniform", [0.0; 2]);
    let source_node = child.node_mut(source).unwrap();
    source_node.base.size_mode = materialcraft_core::SizeMode::Absolute;
    source_node.base.size = [5; 2];
    let output = child.add_node("output", [0.0; 2]);
    child.node_mut(output).unwrap().params.insert("identifier".into(), Value::Text("image".into()));
    child.connect(source, "output", output, "input").unwrap();
    let instance = parent.add_node("graph_instance", [0.0; 2]);
    parent.node_mut(instance).unwrap().params.insert("graph".into(), Value::Text(child.name.clone()));
    let mut package = Package::new("Capped instance");
    package.graphs.extend([parent, child]);

    for caps in [[16, 8], [8, 16]] {
        let cache = Mutex::new(Cache::default());
        for cap in caps {
            let mut options = Options::new(&|_| None);
            options.max_size = Some(cap);
            let cold = cook(&package, 0, &options, &Mutex::new(Cache::default()));
            let expected = cold.image(instance, 0).unwrap();
            assert_eq!((expected.width(), expected.height()), (cap, cap));
            for cached in [false, true] {
                let result = cook(&package, 0, &options, &cache);
                assert_eq!(result.nodes[&instance].cached, cached);
                let actual = result.image(instance, 0).unwrap();
                assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
                assert_eq!(actual.data(), expected.data());
            }
        }
    }
}

#[test]
fn each_instance_image_pin_preserves_its_own_sampling_properties() {
    let mut parent = Graph::new("Caller");
    let mut child = Graph::new("Two fields");
    for graph in [&mut parent, &mut child] {
        graph.size = [6; 2];
        graph.format = OutputFormat::U16;
    }
    let instance = parent.add_node("graph_instance", [0.0; 2]);
    parent.node_mut(instance).unwrap().params.insert("graph".into(), Value::Text("Two fields".into()));
    let mut filters = Vec::new();
    for (name, size, tiling, ratio) in [("first", [2.0, 0.5], [false, true], 0), ("second", [0.5, 2.0], [true, false], 1)] {
        let mut noise = FunctionGraph::default();
        let unit = noise.add_constant(Value::Float(1.0));
        noise.output = Some(noise.add("rand", &[unit], None));
        let source = parent.add_node("pixel_processor", [0.0; 2]);
        let field = parent.node_mut(source).unwrap();
        field.params.insert("function".into(), Value::Function(Box::new(noise)));
        field.params.insert("color_mode".into(), Value::Bool(false));
        field.base.pixel_size_mode = ParameterInheritance::Absolute;
        field.base.pixel_size = size;
        field.base.tiling_mode = ParameterInheritance::Absolute;
        field.base.tiling = tiling;
        field.base.pixel_ratio_mode = ParameterInheritance::Absolute;
        field.base.pixel_ratio = ratio;
        parent.connect(source, "output", instance, name).unwrap();

        let input = child.add_node("input_grayscale", [0.0; 2]);
        child.node_mut(input).unwrap().params.insert("identifier".into(), Value::Text(name.into()));
        let inside = child.add_node("blur", [0.0; 2]);
        child.node_mut(inside).unwrap().params.insert("intensity".into(), Value::Float(12.0));
        child.connect(input, "output", inside, "input").unwrap();
        let output = child.add_node("output", [0.0; 2]);
        child.node_mut(output).unwrap().params.insert("identifier".into(), Value::Text(name.into()));
        child.connect(inside, "output", output, "input").unwrap();

        let flat = parent.add_node("blur", [0.0; 2]);
        parent.node_mut(flat).unwrap().params.insert("intensity".into(), Value::Float(12.0));
        parent.connect(source, "output", flat, "input").unwrap();
        let receiver = parent.add_node("blur", [0.0; 2]);
        parent.node_mut(receiver).unwrap().params.insert("intensity".into(), Value::Float(0.0));
        parent.connect(instance, name, receiver, "input").unwrap();
        filters.push((receiver, flat, size, tiling, ratio));
    }
    let mut package = Package::new("Image pin properties");
    package.graphs.extend([parent, child]);
    let cache = Mutex::new(Cache::default());
    for cached in [false, true] {
        let cooked = cook(&package, 0, &Options::new(&|_| None), &cache);
        assert_eq!(cooked.nodes[&instance].error, None);
        assert_eq!(cooked.nodes[&instance].cached, cached);
        for &(receiver, flat, size, tiling, ratio) in &filters {
            let base = cooked.nodes[&receiver].base;
            assert_eq!((base.pixel_size, base.tiling, base.pixel_ratio), (size, tiling, ratio));
            assert_eq!(cooked.image(receiver, 0).unwrap().data(), cooked.image(flat, 0).unwrap().data());
        }
    }
}

#[test]
fn switching_primary_input_recomputes_inherited_dimensions_and_bypass_source() {
    use materialcraft_core::SizeMode;
    let mut parent = Graph::new("Caller");
    let mut child = Graph::new("Two images");
    let first = child.add_node("input_color", [0.0; 2]);
    let second = child.add_node("input_color", [0.0; 2]);
    let image = child.add_node("uniform", [0.0; 2]);
    let output = child.add_node("output", [0.0; 2]);
    child.connect(image, "output", output, "input").unwrap();
    let instance = parent.add_node("graph_instance", [0.0; 2]);
    let node = parent.node_mut(instance).unwrap();
    node.params.insert("graph".into(), Value::Text(child.name.clone()));
    node.base.size_mode = SizeMode::RelativeToInput;
    node.base.size = [0; 2];
    for (id, name, size, color) in [(first, "small", 3, 0.2), (second, "large", 5, 0.8)] {
        child.node_mut(id).unwrap().params.insert("identifier".into(), Value::Text(name.into()));
        let source = parent.add_node("uniform", [0.0; 2]);
        let n = parent.node_mut(source).unwrap();
        n.base.size_mode = SizeMode::Absolute;
        n.base.size = [size; 2];
        n.params.insert("color".into(), Value::Color([color; 4]));
        parent.connect(source, "output", instance, name).unwrap();
    }
    let mut package = Package::new("Primary image");
    package.graphs.extend([parent, child]);
    let options = Options::new(&|_| None);
    let cache = Mutex::new(Cache::default());
    for bypass in [false, true] {
        package.graphs[0].node_mut(instance).unwrap().disabled = bypass;
        let mut render = |id| {
            package.graphs[1].primary_input = Some(id);
            let cooked = cook(&package, 0, &options, &cache);
            assert!(cooked.nodes[&instance].error.is_none(), "{:?}", cooked.nodes[&instance].error);
            let image = cooked.image(instance, 0).unwrap();
            (image.width(), image.get(0, 0, false)[0])
        };
        let small = render(first);
        let large = render(second);
        assert!(large.0 > small.0);
        if bypass {
            assert!(large.1 > small.1);
        }
    }
}
