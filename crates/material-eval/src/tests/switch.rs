use super::*;
use materialcraft_core::{FunctionGraph, OutputFormat, SizeMode, ValueType};

#[test]
fn a_switch_requests_just_its_selected_pixels_and_keeps_the_other_inputs_properties() {
    let mut graph = Graph::new("Size and quality");
    let fg = graph.add_node("uniform", [0.0; 2]);
    let bg = graph.add_node("uniform", [0.0; 2]);
    let switch = graph.add_node("blend", [0.0; 2]);
    for (id, size, value) in [(fg, [3, 2], 0.25), (bg, [4, 3], 0.75)] {
        let node = graph.node_mut(id).unwrap();
        node.params.insert("color_mode".into(), Value::Bool(false));
        node.params.insert("color".into(), Value::Color([value; 4]));
        node.base.size_mode = SizeMode::Absolute;
        node.base.size = size;
        node.base.format = if id == fg { OutputFormat::U16 } else { OutputFormat::U8 };
    }
    let blend = graph.node_mut(switch).unwrap();
    blend.params.insert("mode".into(), Value::Enum(7));
    blend.functions.insert("opacity".into(), FunctionGraph::input("Quality", ValueType::Float));
    graph.connect(fg, "output", switch, "foreground").unwrap();
    graph.connect(bg, "output", switch, "background").unwrap();
    let mut package = Package::new("Sizes");
    package.graphs.push(graph);
    let cache = Mutex::new(Cache::default());
    let mut options = Options::new(&no_res);

    for (quality, roots) in [(1.0, vec![switch]), (0.0, vec![switch]), (0.5, vec![switch]), (1.0, vec![switch, bg])] {
        options.only = None;
        options.overrides.insert("Quality".into(), Value::Float(quality));
        let eager = cook(&package, 0, &options, &Mutex::new(Cache::new(0)));
        options.only = Some(roots.clone());
        let selected = cook(&package, 0, &options, &cache);
        assert_eq!(selected.nodes[&switch].error, None);
        assert_eq!(selected.nodes.contains_key(&fg), quality > 0.0);
        assert_eq!(selected.nodes.contains_key(&bg), quality < 1.0 || roots.contains(&bg));
        assert_eq!(selected.nodes[&switch].base.format, eager.nodes[&bg].base.format);
        assert_eq!(selected.nodes[&switch].base.size, eager.nodes[&bg].base.size);
        assert_eq!(selected.image(switch, 0), eager.image(switch, 0));
    }

    // An edited inactive image can change the inherited grid while a different branch supplies the pixels
    package.graphs[0].node_mut(bg).unwrap().base.size = [2, 4];
    options.only = Some(vec![switch]);
    let resized = cook(&package, 0, &options, &cache);
    assert!(!resized.nodes.contains_key(&bg));
    assert_eq!(resized.image(switch, 0).map(|i| (i.width(), i.height())), Some((4, 16)));

    // A mask or floating-point operand can make the other image significant
    package.graphs[0].node_mut(bg).unwrap().base.format = OutputFormat::F32;
    assert!(cook(&package, 0, &options, &cache).nodes.contains_key(&bg));
    package.graphs[0].node_mut(bg).unwrap().base.format = OutputFormat::U8;
    package.graphs[0].connect(bg, "output", switch, "mask").unwrap();
    assert!(cook(&package, 0, &options, &cache).nodes.contains_key(&bg));
    package.graphs[0].disconnect(switch, "mask");
    package.graphs[0].node_mut(bg).unwrap().functions.insert("color".into(), FunctionGraph::constant(Value::Bool(true)));
    assert!(cook(&package, 0, &options, &cache).nodes[&bg].error.is_some());
}

#[test]
fn quality_switch_skips_only_unrequested_blur_passes_and_reactivates_edited_inputs() {
    let mut graph = Graph::new("Quality");
    graph.size = [6; 2];
    graph.format = OutputFormat::U16;
    let input = graph.add_node("input_grayscale", [0.0; 2]);
    graph.node_mut(input).unwrap().params.insert("identifier".into(), Value::Text("source".into()));
    let shared = graph.add_node("directional_blur", [0.0; 2]);
    let extra = graph.add_node("directional_blur", [0.0; 2]);
    graph.node_mut(extra).unwrap().params.insert("angle".into(), Value::Float(0.25));
    let combined = graph.add_node("blend", [0.0; 2]);
    graph.node_mut(combined).unwrap().params.insert("opacity".into(), Value::Float(0.5));
    let switch = graph.add_node("blend", [0.0; 2]);
    let blend = graph.node_mut(switch).unwrap();
    blend.params.insert("mode".into(), Value::Enum(7));
    blend.functions.insert("opacity".into(), FunctionGraph::input("Quality", ValueType::Float));
    let output = graph.add_node("output", [0.0; 2]);
    graph.connect(input, "output", shared, "input").unwrap();
    graph.connect(input, "output", extra, "input").unwrap();
    graph.connect(extra, "output", combined, "background").unwrap();
    graph.connect(shared, "output", combined, "foreground").unwrap();
    graph.connect(combined, "output", switch, "foreground").unwrap();
    graph.connect(shared, "output", switch, "background").unwrap();
    graph.connect(switch, "output", output, "input").unwrap();
    let mut package = Package::new("Filters");
    package.graphs.push(graph);
    let cache = Mutex::new(Cache::default());
    let mut options = Options::new(&no_res);
    options.inputs.insert("source".into(), Image::gray(64, 64, |_, y| if y == 0 { 1.0 } else { 0.0 }));
    options.only = Some(vec![output]);
    options.overrides.insert("Quality".into(), Value::Float(0.0));

    let low = cook(&package, 0, &options, &cache);
    assert!(low.nodes.contains_key(&shared));
    assert!(!low.nodes.contains_key(&extra) && !low.nodes.contains_key(&combined));
    assert_eq!(low.image(output, 0).unwrap(), low.image(shared, 0).unwrap());

    // A disconnected value node cannot change the image dependencies
    package.graphs[0].add_node("input_value", [0.0; 2]);
    package.graphs[0].node_mut(extra).unwrap().params.insert("intensity".into(), Value::Float(24.0));
    let edited = cook(&package, 0, &options, &cache);
    assert!(edited.nodes[&switch].cached && !edited.nodes.contains_key(&extra));

    for (quality, preview) in [(0.0, true), (1.0, false), (0.5, false)] {
        options.overrides.insert("Quality".into(), Value::Float(quality));
        options.only = None;
        let eager = cook(&package, 0, &options, &Mutex::new(Cache::new(0)));
        options.only = Some(if preview { vec![output, extra] } else { vec![output] });
        let selected = cook(&package, 0, &options, &cache);

        assert_eq!(selected.image(output, 0).unwrap(), eager.image(output, 0).unwrap());
        assert_eq!(selected.image(extra, 0).unwrap(), eager.image(extra, 0).unwrap());
        assert_eq!(selected.nodes.contains_key(&combined), quality > 0.0);
        assert_eq!(selected.image(output, 0) != low.image(output, 0), quality > 0.0);
    }

    // The full-size kernel checks the angle even when the small probe has zero radius
    options.overrides.insert("Quality".into(), Value::Float(0.0));
    package.graphs[0].node_mut(extra).unwrap().params.insert("angle".into(), Value::Float(f32::MAX));
    let invalid = cook(&package, 0, &options, &cache);
    assert!(invalid.nodes[&extra].error.is_some());
}

#[test]
fn preview_replay_keeps_the_full_graph_switch_key() {
    let mut graph = Graph::new("Preview");
    graph.size = [4; 2];
    let switch = graph.add_node("blend", [0.0; 2]);
    graph.node_mut(switch).unwrap().params.insert("mode".into(), Value::Enum(7));
    for (port, level) in [("background", 0.25), ("foreground", 0.75)] {
        let source = graph.add_node("uniform", [0.0; 2]);
        let node = graph.node_mut(source).unwrap();
        node.params.insert("color_mode".into(), Value::Bool(false));
        node.params.insert("color".into(), Value::Color([level; 4]));
        graph.connect(source, "output", switch, port).unwrap();
    }

    let mut package = Package::new("Preview");
    package.graphs.push(graph);
    let cache = Mutex::new(Cache::new(0));
    let mut options = Options::new(&no_res);
    let full = cook(&package, 0, &options, &cache);
    options.only = Some(vec![switch]);
    options.replay = true;
    let replay = cook(&package, 0, &options, &cache);

    assert_eq!(replay.nodes[&switch].key, full.nodes[&switch].key);
    assert_eq!(replay.image(switch, 0).unwrap(), full.image(switch, 0).unwrap());
}

#[test]
fn a_resident_result_reuses_unchanged_work_and_distinguishes_swapped_inputs() {
    use materialcraft_nodes::atomic::{BlurAxis, BlurExecution, BlurExecutor, GrayFilter};
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    // A zero-displacement warp over constant planes isolates cache and routing behavior
    struct Device(AtomicUsize);
    impl BlurExecutor for Device {
        fn execute(&self, _: &Image, _: &[BlurAxis], _: OutputFormat, _: Option<&AtomicBool>) -> Option<(Image, BlurExecution)> {
            None
        }

        fn gray_filters(&self, inputs: &[&Image], filters: &[GrayFilter], _: Option<&AtomicBool>) -> Option<(Image, BlurExecution)> {
            let [GrayFilter::DirectionalWarp { source, sampling, .. }, GrayFilter::Switch { foreground, background, opacity, destination }] = filters else {
                return None;
            };
            assert_eq!(sampling.step, [0.0; 2]);
            let plane = |slot: usize| inputs.get(slot).copied().unwrap_or(inputs[*source]);
            let value =
                materialcraft_nodes::ops::blend_px(7, plane(*background).get(0, 0, false), plane(*foreground).get(0, 0, false), *opacity, 0, false, true);
            let image = materialcraft_nodes::output_precision::apply(Image::filled(inputs[0].width(), inputs[0].height(), Kind::Gray, value), *destination);
            self.0.fetch_add(1, Ordering::Relaxed);
            Some((
                image,
                BlurExecution {
                    adapter: "test".into(),
                    dispatches: 2,
                    input_upload_bytes: 0,
                    reused_input_bytes: 0,
                    device_copy_bytes: 0,
                    readback_bytes: 0,
                    window_uploads: 0,
                    setup_ms: 0.0,
                    encode_ms: 0.0,
                    submit_to_host_ms: 0.0,
                    device_pass_ms: None,
                },
            ))
        }
    }

    let mut graph = Graph::new("Warp and switch");
    graph.size = [3; 2];
    graph.format = OutputFormat::U16;
    let a = graph.add_node("input_grayscale", [0.0; 2]);
    let b = graph.add_node("input_grayscale", [0.0; 2]);
    for (id, name, level) in [(a, "height", 0.25), (b, "mask", 0.75)] {
        let node = graph.node_mut(id).unwrap();
        node.params.insert("identifier".into(), Value::Text(name.into()));
        node.params.insert("default".into(), Value::Color([level; 4]));
    }
    let warp = graph.add_node("directional_warp", [0.0; 2]);
    graph.node_mut(warp).unwrap().params.insert("intensity".into(), Value::Float(0.0));
    graph.connect(a, "output", warp, "input").unwrap();
    graph.connect(b, "output", warp, "intensity_input").unwrap();
    let switch = graph.add_node("blend", [0.0; 2]);
    graph.node_mut(switch).unwrap().params.extend([("mode".into(), Value::Enum(7)), ("opacity".into(), Value::Float(0.25))]);
    let out = graph.add_node("output", [0.0; 2]);
    graph.connect(switch, "output", out, "input").unwrap();
    let mut package = Package::new("Resident");
    package.graphs.push(graph);
    let cache = Mutex::new(Cache::default());
    let device = Device(AtomicUsize::new(0));
    let mut options = Options::new(&no_res);
    options.depth = 1;
    options.only = Some(vec![out]);
    options.blur_executor = Some(&device);

    for (fg, bg, submissions) in [(warp, b, 1), (warp, b, 1), (b, warp, 2), (warp, b, 2)] {
        package.graphs[0].connect(fg, "output", switch, "foreground").unwrap();
        package.graphs[0].connect(bg, "output", switch, "background").unwrap();
        let reference = cook(&package, 0, &Options::new(&no_res), &Mutex::new(Cache::new(0)));
        let before = device.0.load(Ordering::Relaxed);
        let result = cook(&package, 0, &options, &cache);
        assert_eq!(result.image(out, 0), reference.image(out, 0));
        assert_eq!(device.0.load(Ordering::Relaxed), submissions);
        assert_eq!(result.gpu_work.dispatches, if submissions == before { 0 } else { 2 });
    }

    options.only = Some(vec![out, warp]);
    let requested = cook(&package, 0, &options, &cache);
    assert!(requested.image(warp, 0).is_some());
    assert_eq!(device.0.load(Ordering::Relaxed), 2);
}

#[test]
fn switch_property_probes_share_instance_digests_with_the_pixel_cook() {
    let mut leaf = Graph::new("Leaf");
    let source = leaf.add_node("uniform", [0.0; 2]);
    let output = leaf.add_node("output", [0.0; 2]);
    leaf.connect(source, "output", output, "input").unwrap();
    let (mut parent, instance) = instancing("Parent", &leaf.name);
    let blend = parent.add_node("blend", [0.0; 2]);
    parent.node_mut(blend).unwrap().params.insert("mode".into(), Value::Enum(7));
    parent.connect(instance, "output", blend, "foreground").unwrap();
    let mut package = Package::new("Nested switch");
    package.graphs.extend([parent, leaf]);
    let options = Options { only: Some(vec![blend]), ..Options::new(&no_res) };
    let calls = crate::graph_calls::GraphCalls::for_graph(&package.graphs[0], &[], Default::default(), Default::default());
    let prepared = crate::prepared_graph::PreparedGraph::new(&package, &package.graphs[0], &options, &Default::default());
    assert!(crate::switch_plan::eligible(&package, &package.graphs[0], &prepared, &options, &calls));
    assert!(pollster::block_on(crate::switch_plan::properties(&package, 0, None, &options, &calls)).is_some());
    let hashed = calls.digests.lock().unwrap().bodies_hashed;
    assert!(hashed > 0);
    let cache = Mutex::new(Cache::default());
    let cooked = pollster::block_on(calls.drive(crate::graph_execution::cook_graph(&package, 0, &options, &cache, &calls), &cache));
    assert!(cooked.nodes[&blend].error.is_none());
    assert_eq!(calls.digests.lock().unwrap().bodies_hashed, hashed);
}

#[test]
fn nested_fractional_switches_share_property_frames_with_later_probes() {
    let mut package = Package::new("Nested");
    const LEVELS: usize = 100;
    for level in 0..LEVELS {
        let (mut graph, input) = instancing(&format!("G{level}"), &format!("G{}", level + 1));
        let output = graph.nodes.last().unwrap().id;
        if level + 1 == LEVELS {
            graph.node_mut(input).unwrap().def = "uniform".into();
        }
        let solid = graph.add_node("uniform", [0.0; 2]);
        let blend = graph.add_node("blend", [0.0; 2]);
        graph.node_mut(solid).unwrap().params.insert("color_mode".into(), Value::Bool(false));
        let params = &mut graph.node_mut(blend).unwrap().params;
        params.insert("mode".into(), Value::Enum(7));
        params.insert("opacity".into(), Value::Float(0.5));
        graph.connect(input, "output", blend, "foreground").unwrap();
        graph.connect(solid, "output", blend, "background").unwrap();
        graph.connect(blend, "output", output, "input").unwrap();
        package.graphs.push(graph);
    }
    let root = package.graphs[0].nodes[1].id;
    let history = Mutex::new(Cache::new(0));
    let mut options = Options::new(&no_res);
    let expected = cook(&package, 0, &options, &history);
    options.only = Some(vec![root]);
    let properties = Arc::new(crate::switch_plan::PropertyCache::default());
    let result = pollster::block_on(crate::graph_calls::cook_with_digests(&package, 0, &options, &history, None, Default::default(), properties.clone()));
    assert!(result.nodes.values().all(|n| n.error.is_none()));
    assert_eq!(result.image(root, 0).unwrap(), expected.image(root, 0).unwrap());
    assert!(properties.frames.load(std::sync::atomic::Ordering::Relaxed) <= 3 * LEVELS);
    assert!(history.lock().unwrap().is_empty());
}

#[test]
fn switch_skips_unselected_transforms_but_keeps_their_validation() {
    let mut graph = Graph::new("Transformed inputs");
    graph.size = [4; 2];
    graph.format = OutputFormat::U16;
    let source = graph.add_node("input_grayscale", [0.0; 2]);
    graph.node_mut(source).unwrap().params.insert("identifier".into(), Value::Text("source".into()));
    let switch = graph.add_node("blend", [0.0; 2]);
    graph.node_mut(switch).unwrap().params.insert("mode".into(), Value::Enum(7));
    let [fg, bg] = [("foreground", 0.25), ("background", 0.5)].map(|(port, offset)| {
        let transform = graph.add_node("transformation", [0.0; 2]);
        graph.node_mut(transform).unwrap().params.insert("offset".into(), Value::Float2([offset, 0.0]));
        graph.connect(source, "output", transform, "input").unwrap();
        graph.connect(transform, "output", switch, port).unwrap();
        transform
    });
    let mut package = Package::new("Transforms");
    package.graphs.push(graph);
    let history = Mutex::new(Cache::new(0));
    let mut options = Options::new(&no_res);
    options.inputs.insert("source".into(), Image::gray(16, 16, |x, _| x as f32 / 16.0));
    for opacity in [0.0, 0.5, 1.0] {
        package.graphs[0].node_mut(switch).unwrap().params.insert("opacity".into(), Value::Float(opacity));
        options.only = None;
        let eager = cook(&package, 0, &options, &history);
        assert_ne!(eager.image(fg, 0).unwrap(), eager.image(bg, 0).unwrap());
        options.only = Some(vec![switch]);
        let selected = cook(&package, 0, &options, &history);
        assert_eq!(selected.nodes.contains_key(&fg), opacity > 0.0);
        assert_eq!(selected.nodes.contains_key(&bg), opacity < 1.0);
        assert_eq!(selected.image(switch, 0).unwrap(), eager.image(switch, 0).unwrap());
    }

    package.graphs[0].node_mut(bg).unwrap().params.insert("matrix".into(), Value::Float4([0.0; 4]));
    let invalid = cook(&package, 0, &options, &history);
    assert!(invalid.nodes[&bg].error.is_some());
}

#[test]
fn nested_switch_reuses_the_pattern_and_skips_unrequested_transformed_levels() {
    use materialcraft_core::{PatternGraph, PatternNodeKind};
    let mut graph = Graph::new("Octaves");
    graph.size = [5; 2];
    graph.format = OutputFormat::U16;
    let pattern = graph.add_node("fx_map", [0.0; 2]);
    let mut drawing = PatternGraph::with_root(PatternNodeKind::Quadrant);
    drawing.nodes[0].parameters.insert("patterntype".into(), Value::Int(2));
    graph.node_mut(pattern).unwrap().params.extend([("pattern".into(), Value::PatternGraph(Box::new(drawing))), ("color_mode".into(), Value::Bool(false))]);
    let transform = graph.add_node("transformation", [0.0; 2]);
    let gradient = graph.add_node("gradient_map", [0.0; 2]);
    graph.node_mut(gradient).unwrap().params.insert("color_mode".into(), Value::Bool(false));
    let extra = graph.add_node("levels", [0.0; 2]);
    let levels = graph.node_mut(extra).unwrap();
    levels.base.size_mode = SizeMode::Absolute;
    levels.base.size = [4, 3];
    levels.base.format = OutputFormat::U8;
    levels.params.insert("out_high".into(), Value::Float4([0.25; 4]));
    let shared = graph.add_node("blur", [0.0; 2]);
    let switch = graph.add_node("blend", [0.0; 2]);
    let blend = graph.node_mut(switch).unwrap();
    blend.params.insert("mode".into(), Value::Enum(7));
    blend.functions.insert("opacity".into(), FunctionGraph::input("Detail", ValueType::Float));
    let output = graph.add_node("output", [0.0; 2]);
    graph.connect(pattern, "output", transform, "input").unwrap();
    graph.connect(transform, "output", gradient, "input").unwrap();
    graph.connect(gradient, "output", extra, "input").unwrap();
    graph.connect(pattern, "output", shared, "input").unwrap();
    graph.connect(shared, "output", switch, "foreground").unwrap();
    graph.connect(extra, "output", switch, "background").unwrap();
    graph.connect(switch, "output", output, "input").unwrap();
    let mut package = Package::new("Switch");
    package.graphs.push(graph);
    let history = Mutex::new(Cache::default());
    let mut options = Options { depth: 1, ..Options::new(&no_res) };
    for (detail, preview) in [(1.0, false), (1.0, true), (0.0, false), (0.5, false)] {
        options.overrides.insert("Detail".into(), Value::Float(detail));
        options.only = None;
        let reference = cook(&package, 0, &options, &Mutex::new(Cache::new(0)));
        options.only = Some(if preview { vec![output, gradient] } else { vec![output] });
        let result = cook(&package, 0, &options, &history);
        assert!(result.nodes.values().all(|node| node.error.is_none()));
        assert_eq!(result.image(output, 0).unwrap(), reference.image(output, 0).unwrap());
        assert_eq!(result.nodes[&switch].base.format, reference.nodes[&switch].base.format);
        assert_eq!(result.nodes[&switch].base.size, reference.nodes[&switch].base.size);
        assert_eq!(result.nodes.contains_key(&extra), detail < 1.0);
        assert_eq!(result.nodes.contains_key(&transform), detail < 1.0 || preview);
        if preview {
            assert_eq!(result.image(gradient, 0).unwrap(), reference.image(gradient, 0).unwrap());
        }
    }

    options.overrides.insert("Detail".into(), Value::Float(1.0));
    package.graphs[0].node_mut(transform).unwrap().params.insert("matrix".into(), Value::Float4([0.0; 4]));
    let invalid = cook(&package, 0, &options, &history);
    assert!(invalid.nodes[&transform].error.is_some());
}
