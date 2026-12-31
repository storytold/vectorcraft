use super::{Error, Limits, MAX_SIDE, MapOutput, Maps, Pictures, channel_of, draw_maps, fill_maps, map_outputs};
use craft_texture::{Image, Kind};
use materialcraft_core::{Graph, Package};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64};

fn parameter(name: &str, tag: &str, value: &str) -> String {
    format!(r#"<parameter><name v="{name}"/><relativeTo v="0"/><paramValue><{tag} v="{value}"/></paramValue></parameter>"#)
}

fn filter(uid: u32, name: &str, wires: &[(&str, u32)], parameters: &str) -> String {
    let body = format!(r#"<compFilter><filter v="{name}"/><parameters>{parameters}</parameters></compFilter>"#);
    node(uid, wires, &body)
}

fn node(uid: u32, wires: &[(&str, u32)], implementation: &str) -> String {
    let wires: String = wires
        .iter()
        .map(|(input, from)| format!(r#"<connection><identifier v="{input}"/><connRef v="{from}"/><connRefOutput v="{from}1"/></connection>"#))
        .collect();
    format!(
        r#"<compNode><uid v="{uid}"/><compOutputs><compOutput><uid v="{uid}1"/><comptype v="1"/></compOutput></compOutputs><connections>{wires}</connections>
        <compImplementation>{implementation}</compImplementation></compNode>"#
    )
}

/// A graph with these nodes, and an output of each usage that shows the node with the uid.
fn graph(name: &str, nodes: &str, outputs: &[(&str, u32)]) -> String {
    let mut declared = String::new();
    let mut bridges = String::new();
    for (index, (usage, from)) in outputs.iter().enumerate() {
        let uid = 900 + index as u32;
        declared.push_str(&format!(
            r#"<graphoutput><identifier v="{usage}"/><uid v="{uid}"/><usages><usage><name v="{usage}"/></usage></usages></graphoutput>"#
        ));
        bridges.push_str(&node(uid + 50, &[("inputNodeOutput", *from)], &format!(r#"<compOutputBridge><output v="{uid}"/></compOutputBridge>"#)));
    }
    format!(r#"<graph><identifier v="{name}"/><graphOutputs>{declared}</graphOutputs><compNodes>{nodes}{bridges}</compNodes></graph>"#)
}

fn package(graphs: &str) -> Vec<u8> {
    format!("<package><content>{graphs}</content></package>").into_bytes()
}

fn uniform(uid: u32, color: &str) -> String {
    filter(uid, "uniform", &[], &(parameter("colorswitch", "constantValueBool", "1") + &parameter("outputcolor", "constantValueFloat4", color)))
}

fn maps(bytes: &[u8], size: [u32; 2]) -> Result<Maps, Error> {
    draw_maps(bytes, None, size, &Limits::default(), None)
}

#[test]
fn every_usage_reaches_its_own_map() {
    let usages = ["baseColor", "normal", "roughness", "metallic", "height", "ambientOcclusion", "opacity"];
    let nodes: String = (1..=7).map(|uid| uniform(uid, &format!("0.{uid} 0.{uid} 0.{uid} 1"))).collect();
    let outputs: Vec<_> = usages.into_iter().zip(1..).collect();
    let maps = maps(&package(&graph("All", &nodes, &outputs)), [16, 8]).unwrap();

    let drawn = [&maps.base_color, &maps.normal, &maps.roughness, &maps.metallic, &maps.height, &maps.ambient_occlusion, &maps.opacity];
    for (index, map) in drawn.into_iter().enumerate() {
        let map = map.as_ref().unwrap();
        assert_eq!((map.width(), map.height()), (16, 8), "{}", usages[index]);
        assert!((map.get(3, 3, false)[0] - (index + 1) as f32 / 10.0).abs() < 0.005, "{}: {:?}", usages[index], map.get(3, 3, false));
    }
    assert!(maps.warnings.is_empty(), "{:?}", maps.warnings);
}

#[test]
fn a_map_without_an_output_is_none_and_the_first_output_wins() {
    let nodes = uniform(1, "0.25 0.25 0.25 1") + &uniform(2, "0.75 0.75 0.75 1");
    let maps = maps(&package(&graph("Two", &nodes, &[("roughness", 1), ("roughness", 2)])), [4, 4]).unwrap();
    assert!((maps.roughness.unwrap().get(0, 0, false)[0] - 0.25).abs() < 0.005);
    assert!(maps.base_color.is_none() && maps.opacity.is_none());
}

#[test]
fn an_output_that_is_not_used_is_not_drawn() {
    let nodes = uniform(1, "1 1 1 1") + &filter(2, "notafilter", &[], "");
    for unused in ["roughness", "specular"] {
        let bytes = package(&graph("Two", &nodes, &[("roughness", 1), (unused, 2)]));
        let roughness = maps(&bytes, [2, 2]).unwrap().roughness.unwrap();
        assert_eq!(roughness.get(0, 0, false)[0], 1.0, "{unused}");
    }
}

#[test]
fn maps_packed_into_one_image_come_apart() {
    let text = String::from_utf8(package(&graph("Packed", &uniform(1, "0.25 0.5 0.75 1"), &[("ambientOcclusion", 1), ("roughness", 1)]))).unwrap();
    let rows = r#"<usages><usage><name v="ambientOcclusion"/><components v="R"/></usage><usage><name v="roughness"/><components v="G"/></usage>
        <usage><name v="metallic"/><components v="B"/></usage></usages>"#;
    let packed = text.replace(r#"<usages><usage><name v="ambientOcclusion"/></usage></usages>"#, rows);
    assert_ne!(packed, text);
    let maps = maps(packed.as_bytes(), [2, 2]).unwrap();
    let gray = |map: Option<Image>| map.filter(|map| map.kind() == Kind::Gray).unwrap().get_gray(1, 1, false);
    assert!((gray(maps.ambient_occlusion) - 0.25).abs() < 0.005);
    assert!((gray(maps.metallic) - 0.75).abs() < 0.005);
    // The output whose main usage is roughness comes before a channel of another one
    assert_eq!(maps.roughness.unwrap().kind(), Kind::Color);
}

#[test]
fn a_graph_over_the_limits_does_not_stop_another_one() {
    let mut looped = graph("Looped", "", &[]);
    for index in 0..40 {
        looped.push_str(&function(&format!("F{index}"), 51 + index, &sum_of_calls(&[&format!("F{}", index + 1)])));
    }
    looped.push_str(&function("F40", 200, QUARTER));
    let bytes = package(&(looped + &graph("Small", &uniform(1, "1 1 1 1"), &[("height", 1)])));
    let limits = Limits { levels: 2, ..Limits::default() };
    let height = draw_maps(&bytes, None, [2, 2], &limits, None).unwrap().height.unwrap();
    assert_eq!(height.get(0, 0, false)[0], 1.0);

    let deep = blend_by_function(&(function("Top", 50, &sum_of_calls(&["F0"])) + &function("F0", 51, QUARTER)));
    assert!(matches!(draw_maps(&deep, None, [2, 2], &limits, None), Err(Error::TooDeep)));
}

#[test]
fn grayscale_channels_keep_the_image_and_alpha_is_opaque() {
    let image = Image::filled(2, 1, Kind::Gray, [0.25; 4]);
    for channel in 0..3 {
        assert_eq!(channel_of(&image, Some(channel)), image);
    }
    let alpha = channel_of(&image, Some(3));
    assert_eq!(alpha.kind(), Kind::Gray);
    assert_eq!(alpha.data(), &[1.0, 1.0]);
}

#[test]
fn an_output_of_a_number_is_not_a_map() {
    let value = format!(r#"<parameter><name v="function"/><relativeTo v="0"/><paramValue>{QUARTER}</paramValue></parameter>"#);
    let number = filter(1, "valueprocessor", &[], &value);
    let outputs = [("height", 1)];
    assert!(matches!(maps(&package(&graph("Number", &number, &outputs)), [2, 2]), Err(Error::NoMaps)));

    // The first graph with a map is drawn, also when a number comes before the image of a usage
    let both = graph("Number", &number, &outputs) + &graph("Both", &(number + &uniform(2, "1 1 1 1")), &[("height", 1), ("height", 2)]);
    assert!(maps(&package(&both), [2, 2]).unwrap().height.is_some());
}

#[test]
fn a_picture_that_cannot_be_decoded_is_named() {
    let mut package = Package::new("file");
    package.resources.push(materialcraft_core::Resource::new("broken", "broken.png", materialcraft_core::ResourceBytes::new(vec![1, 2, 3])));
    let pixels = AtomicU64::new(100);
    let pictures = Pictures::new(&package, &pixels, None);
    assert!(pictures.decode("broken").is_none() && pictures.decode("absent").is_none());
    assert!(!pictures.over_limit());
    let failed = pictures.into_failed();
    assert!(failed.len() == 1 && failed.iter().all(|text| text.contains("`broken`")), "{failed:?}");
}

#[test]
fn the_graph_is_found_by_name_or_is_the_first_with_a_map() {
    let gray = |name: &str, value: &str| graph(name, &uniform(1, &format!("{value} {value} {value} 1")), &[("height", 1)]);
    let bytes = package(&(graph("Empty", "", &[]) + &gray("First", "0.2") + &gray("Second", "0.6")));
    let height = |name: Option<&str>| draw_maps(&bytes, name, [2, 2], &Limits::default(), None).map(|maps| maps.height.unwrap().get(0, 0, false)[0]);

    assert!((height(None).unwrap() - 0.2).abs() < 0.005);
    assert!((height(Some("Second")).unwrap() - 0.6).abs() < 0.005);
    assert!(matches!(height(Some("Third")), Err(Error::Graph(message)) if message.contains("Third")));
    assert!(matches!(height(Some("Empty")), Err(Error::NoMaps)));
    assert!(matches!(maps(&package(""), [2, 2]), Err(Error::NoMaps)));
}

#[test]
fn sides_are_powers_of_two_up_to_8192() {
    let bytes = package(&graph("One", &uniform(1, "1 1 1 1"), &[("height", 1)]));
    for side in [0, 3, 1000, 16384] {
        assert!(matches!(maps(&bytes, [4, side]), Err(Error::Size(bad)) if bad == side));
    }
    let strip = maps(&bytes, [MAX_SIDE, 1]).unwrap().height.unwrap();
    assert_eq!((strip.width(), strip.height()), (8192, 1));
}

#[test]
fn a_file_that_is_not_a_material_is_an_error() {
    for bad in [&b""[..], b"PK\x03\x04", b"<svg/>", b"\x89PNG\r\n\x1a\n"] {
        assert!(matches!(maps(bad, [2, 2]), Err(Error::File(_))), "{bad:?}");
    }
}

#[test]
fn an_unknown_node_names_itself() {
    let bytes = package(&graph("Odd", &filter(1, "notafilter", &[], ""), &[("height", 1)]));
    let error = maps(&bytes, [2, 2]).unwrap_err();
    assert!(matches!(&error, Error::Draw(_)), "{error:?}");
}

#[test]
fn each_limit_has_its_own_error() {
    let nodes = uniform(1, "1 1 1 1") + &filter(2, "blur", &[("input1", 1)], &parameter("intensity", "constantValueFloat1", "2"));
    let bytes = package(&graph("Blur", &nodes, &[("height", 2)]));
    let draw = |limits: Limits| draw_maps(&bytes, None, [32, 32], &limits, None);
    let limits = Limits::default();

    assert!(draw(limits).is_ok());
    assert!(draw(Limits { file_bytes: bytes.len() as u64, ..limits }).is_ok());
    assert!(matches!(draw(Limits { file_bytes: bytes.len() as u64 - 1, ..limits }), Err(Error::FileTooLarge { .. })));
    assert!(draw(Limits { nodes: 3, ..limits }).is_ok());
    assert!(matches!(draw(Limits { nodes: 2, ..limits }), Err(Error::TooManyNodes { nodes: 3, limit: 2 })));
    assert!(matches!(draw(Limits { levels: 0, ..limits }), Err(Error::TooDeep)));
    assert!(matches!(draw(Limits { pixels: 1024, ..limits }), Err(Error::TooManyPixels { limit: 1024 })));
}

#[test]
fn a_picture_counts_against_the_pixels_and_a_node_reads_it() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="#ff0000"/></svg>"##;
    let bitmap = filter(1, "bitmap", &[], &parameter("bitmapresourcepath", "constantValueString", "pkg:///red?dependency=5"));
    let xml = format!(
        r#"<package><dependencies><dependency><filename v="?himself"/><uid v="5"/></dependency></dependencies><content>
        <resource><identifier v="red"/><type v="svg"/><format v="svg"/><filepath v="red.svg"/></resource>{}</content></package>"#,
        graph("Picture", &bitmap, &[("baseColor", 1)])
    );
    let mut writer = craft_zip::Writer::new();
    writer.add("package.sbs", xml.as_bytes(), craft_zip::Compression::Deflated).unwrap();
    writer.add("red.svg", svg.as_bytes(), craft_zip::Compression::Deflated).unwrap();
    let bytes = writer.finish().unwrap();

    let color = maps(&bytes, [8, 8]).unwrap().base_color.unwrap().get(4, 4, false);
    assert!(color[0] > 0.99 && color[1] < 0.01, "{color:?}");
    let few = Limits { pixels: 4095, ..Limits::default() };
    assert!(matches!(draw_maps(&bytes, None, [8, 8], &few, None), Err(Error::TooManyPixels { .. })));
}

#[test]
fn an_archived_graph_draws_its_own_picture_with_a_shared_resource_name() {
    let resource = r#"<resource><identifier v="shape"/><type v="svg"/><format v="svg"/><filepath v="shape.svg"/></resource>"#;
    let bitmap = filter(1, "bitmap", &[], &parameter("bitmapresourcepath", "constantValueString", "pkg:///shape?dependency=5"));
    let picture = graph("Picture", &bitmap, &[("baseColor", 1)]);
    let source = format!(
        r#"<package><dependencies><dependency><filename v="?himself"/><uid v="5"/></dependency></dependencies>
        <content>{resource}{picture}</content></package>"#
    );
    let instance = node(
        1,
        &[],
        r#"<compInstance><path v="pkg:///Picture?dependency=2"/><materialcraftInterface/>
        <outputBridgings><outputBridging><uid v="11"/><identifier v="baseColor"/></outputBridging></outputBridgings></compInstance>"#,
    );
    let main = graph("Main", &instance, &[("baseColor", 1)]);
    let root = format!(
        r#"<package><dependencies><dependency><filename v="libs/source.sbs"/><uid v="2"/></dependency></dependencies>
        <content>{resource}{main}</content></package>"#
    );
    let svg = |color| format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="2" height="2" fill="{color}"/></svg>"#);
    let mut zip = craft_zip::Writer::new();
    for (name, text) in [("package.sbs", root), ("shape.svg", svg("red")), ("libs/source.sbs", source), ("libs/shape.svg", svg("lime"))] {
        zip.add(name, text.as_bytes(), craft_zip::Compression::Stored).unwrap();
    }

    let bytes = zip.finish().unwrap();
    let maps = draw_maps(&bytes, Some("Main"), [2, 2], &Limits::default(), None).unwrap();
    let color = maps.base_color.unwrap().get(1, 1, false);
    assert!(color[0] < 0.01 && color[1] > 0.99 && color[2] < 0.01, "{color:?}");
}

/// The value of a function: calls of other functions of the file, added in pairs from the left.
fn sum_of_calls(names: &[&str]) -> String {
    let call = |uid: usize, name: &str| {
        format!(
            r#"<paramNode><uid v="{uid}"/><function v="instance"/><type v="256"/><funcDatas><funcData><name v="instance"/><constantValue>
            <constantValueString v="pkg:///{name}?dependency=5"/></constantValue></funcData></funcDatas></paramNode>"#
        )
    };
    let mut nodes: String = names.iter().enumerate().map(|(index, name)| call(index + 1, name)).collect();
    let mut root = 1;
    for index in 1..names.len() {
        let (sum, right) = (100 + index, index + 1);
        nodes.push_str(&format!(
            r#"<paramNode><uid v="{sum}"/><function v="add"/><type v="256"/><connections>
            <connection><identifier v="a"/><connRef v="{root}"/></connection>
            <connection><identifier v="b"/><connRef v="{right}"/></connection></connections></paramNode>"#
        ));
        root = sum;
    }
    format!(r#"<dynamicValue><rootnode v="{root}"/><paramNodes>{nodes}</paramNodes></dynamicValue>"#)
}

fn function(name: &str, uid: usize, value: &str) -> String {
    format!(r#"<function><identifier v="{name}"/><uid v="{uid}"/><paraminputs/><type v="256"/><paramValue>{value}</paramValue></function>"#)
}

const QUARTER: &str = r#"<dynamicValue><rootnode v="1"/><paramNodes><paramNode><uid v="1"/><function v="const_float1"/><type v="256"/>
    <funcDatas><funcData><name v="const_float1"/><constantValue><constantValueFloat1 v="0.25"/></constantValue></funcData></funcDatas>
    </paramNode></paramNodes></dynamicValue>"#;

/// A file with these functions, and a white blend over black whose opacity is the function `Top`.
fn blend_by_function(functions: &str) -> Vec<u8> {
    let opacity = format!(r#"<parameter><name v="opacitymult"/><relativeTo v="0"/><paramValue>{}</paramValue></parameter>"#, sum_of_calls(&["Top"]));
    let nodes = uniform(1, "1 1 1 1") + &uniform(2, "0 0 0 1") + &filter(3, "blend", &[("source", 1), ("destination", 2)], &opacity);
    format!(
        r#"<package><dependencies><dependency><filename v="?himself"/><uid v="5"/></dependency></dependencies>
        <content>{functions}{}</content></package>"#,
        graph("Blend", &nodes, &[("height", 3)])
    )
    .into_bytes()
}

#[test]
fn a_parameter_reads_the_functions_of_the_file() {
    let functions = function("Quarter", 50, QUARTER) + &function("Top", 51, &sum_of_calls(&["Quarter", "Quarter", "Quarter"]));
    let height = maps(&blend_by_function(&functions), [2, 2]).unwrap().height.unwrap().get(0, 0, false);
    assert!((height[0] - 0.75).abs() < 1e-3, "{height:?}");
}

#[test]
fn functions_that_double_their_calls_are_an_error_instead_of_endless_work() {
    let mut functions = function("Top", 50, &sum_of_calls(&["F0", "F0"]));
    for index in 0..60 {
        let next = format!("F{}", index + 1);
        functions.push_str(&function(&format!("F{index}"), 51 + index, &sum_of_calls(&[&next, &next])));
    }
    functions.push_str(&function("F60", 200, QUARTER));
    let bytes = blend_by_function(&functions);
    assert!(matches!(maps(&bytes, [2, 2]), Err(Error::TooManyNodes { .. })));
    // The evaluator has a limit of its own
    let limits = Limits { nodes: u64::MAX, ..Limits::default() };
    assert!(matches!(draw_maps(&bytes, None, [2, 2], &limits, None), Err(Error::Draw(_))));
}

#[test]
fn a_function_of_another_file_is_named_in_the_error() {
    let error = maps(&blend_by_function(""), [2, 2]).unwrap_err();
    assert!(matches!(&error, Error::Draw(text) if text.contains("Top")), "{error:?}");
}

#[test]
fn a_set_flag_cancels() {
    let bytes = package(&graph("One", &uniform(1, "1 1 1 1"), &[("height", 1)]));
    let flag = AtomicBool::new(true);
    assert!(matches!(draw_maps(&bytes, None, [2, 2], &Limits::default(), Some(&flag)), Err(Error::Canceled)));
}

#[test]
fn an_oversized_number_graph_is_skipped_but_an_oversized_image_graph_stops_selection() {
    let value = format!(r#"<parameter><name v="function"/><relativeTo v="0"/><paramValue>{QUARTER}</paramValue></parameter>"#);
    let extra = uniform(2, "0 0 0 1");
    let tail = graph("Small", &uniform(1, "1 1 1 1"), &[("height", 1)]);
    let limits = Limits { nodes: 2, ..Limits::default() };
    let number = graph("Number", &(filter(1, "valueprocessor", &[], &value) + &extra), &[("height", 1)]);
    let bytes = package(&(number + &tail));
    let map = draw_maps(&bytes, None, [2, 2], &limits, None).unwrap().height.unwrap();
    assert_eq!(map.get(0, 0, false), [1.0; 4]);
    assert!(matches!(draw_maps(&bytes, Some("Number"), [2, 2], &limits, None), Err(Error::TooManyNodes { limit: 2, .. })));

    let image = graph("Image", &(uniform(1, "0 0 0 1") + &extra), &[("height", 1)]);
    assert!(matches!(draw_maps(&package(&(image + &tail)), None, [2, 2], &limits, None), Err(Error::TooManyNodes { nodes: 3, limit: 2 })));

    // The linked source can replace the instance's stale numeric port type.
    let instance = node(
        1,
        &[],
        r#"<compInstance><path v="pkg:///Small?dependency=5"/><materialcraftInterface/>
        <outputBridgings><outputBridging><uid v="11"/><identifier v="height"/></outputBridging></outputBridgings></compInstance>"#,
    )
    .replace(r#"<comptype v="1"/>"#, r#"<comptype v="256"/>"#);
    let caller = graph("Instance", &(instance + &extra), &[("height", 1)]);
    let xml = format!(
        r#"<package><dependencies><dependency><filename v="?himself"/><uid v="5"/></dependency></dependencies>
        <content>{caller}{tail}</content></package>"#
    );
    assert!(matches!(draw_maps(xml.as_bytes(), None, [2, 2], &limits, None), Err(Error::TooManyNodes { limit: 2, .. })));
}

#[test]
fn an_automatic_graph_choice_checks_the_root_before_folders() {
    let inside = graph("Inside", &uniform(1, "0 0 0 1"), &[("height", 1)]);
    let root = graph("Root", &uniform(1, "1 1 1 1"), &[("height", 1)]);
    let bytes = package(&format!(r#"<group><identifier v="Folder"/><content>{inside}</content></group>{root}"#));
    assert_eq!(maps(&bytes, [2, 2]).unwrap().height.unwrap().get(0, 0, false)[0], 1.0);
    let folder = draw_maps(&bytes, Some("Folder/Inside"), [2, 2], &Limits::default(), None).unwrap();
    assert_eq!(folder.height.unwrap().get(0, 0, false)[0], 0.0);
}

#[test]
fn a_disabled_output_resamples_an_absolute_input_to_the_requested_size() {
    let input = uniform(1, "1 1 1 1").replace("</parameters>", &format!("{}</parameters>", parameter("outputsize", "constantValueInt2", "4 5")));
    let graph = graph("Absolute", &input, &[("height", 1)]).replace(r#"<uid v="950"/>"#, r#"<uid v="950"/><materialcraftDisabled v="1"/>"#);
    let map = maps(&package(&graph), [4, 8]).unwrap().height.unwrap();
    assert_eq!((map.width(), map.height()), (4, 8));
    assert_eq!(map.get(3, 7, false)[0], 1.0);
}

#[test]
fn many_tagged_outputs_share_the_type_of_a_long_pass_through_chain() {
    use materialcraft_core::{ComponentUsage, Connection, Value};

    let mut graph = Graph::new("Shared");
    let mut source = graph.add_node("input_value", [0.0; 2]);
    for _ in 0..24_000 {
        let id = graph.add_node("dot", [0.0; 2]);
        graph.connections.push(Connection { from: source, from_port: "output".into(), to: id, to_port: "input".into() });
        source = id;
    }
    let usage = ComponentUsage::index("baseColor");
    for _ in 0..10_000 {
        let id = graph.add_node("output", [0.0; 2]);
        graph.nodes.last_mut().unwrap().params.insert("usage".into(), Value::Enum(usage));
        graph.connections.push(Connection { from: source, from_port: "output".into(), to: id, to_port: "input".into() });
    }
    let image = graph.add_node("uniform", [0.0; 2]);
    let output = graph.add_node("output", [0.0; 2]);
    graph.nodes.last_mut().unwrap().params.insert("usage".into(), Value::Enum(usage));
    graph.connections.push(Connection { from: image, from_port: "output".into(), to: output, to_port: "input".into() });
    let outputs = map_outputs(&graph);
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs["baseColor"].node, output);
}

#[test]
fn a_draw_error_keeps_the_picture_decoders_message() {
    use materialcraft_nodes::BitmapColorSpace;

    let bitmap = filter(1, "bitmap", &[], &parameter("bitmapresourcepath", "constantValueString", "pkg:///broken?dependency=5"));
    let graph = graph("Picture", &bitmap, &[("baseColor", 1)]);
    let xml = format!(
        r#"<package><dependencies><dependency><filename v="?himself"/><uid v="5"/></dependency></dependencies>
        <content><resource><identifier v="broken"/><type v="bitmap"/><format v="png"/><filepath v="broken.png"/></resource>{graph}</content></package>"#
    );
    let broken = b"not a picture";
    let decoder = crate::image::decode(broken, BitmapColorSpace::FromFile, Limits::default().pixels).unwrap_err().to_string();
    let mut zip = craft_zip::Writer::new();
    zip.add("package.sbs", xml.as_bytes(), craft_zip::Compression::Stored).unwrap();
    zip.add("broken.png", broken, craft_zip::Compression::Stored).unwrap();
    let error = maps(&zip.finish().unwrap(), [2, 2]).unwrap_err();
    assert!(
        matches!(error, Error::Draw(text) if text.contains("no bitmap resource") && text.contains(&format!("The picture `broken` was not read: {decoder}")))
    );
}

#[test]
fn an_unknown_packed_selector_warns_and_keeps_the_whole_image() {
    let graph = graph("Packed", &uniform(1, "0.25 0.5 0.75 1"), &[("height", 1)]);
    let original = maps(&package(&graph), [2, 2]).unwrap().height.unwrap();
    for (selector, count) in [("rg", 1), ("rGb", 0), ("RgBa", 0), ("", 0)] {
        let graph = graph.replace(r#"<name v="height"/>"#, &format!(r#"<name v="height"/><components v="{selector}"/>"#));
        let maps = maps(&package(&graph), [2, 2]).unwrap();
        assert_eq!(maps.height.as_ref(), Some(&original));
        assert_eq!(maps.warnings.len(), count);
        if count != 0 {
            assert!(maps.warnings[0].contains("`height`") && maps.warnings[0].contains("`rg`"), "{:?}", maps.warnings);
        }
    }
}

#[test]
fn file_text_cannot_masquerade_as_a_pixel_limit_error() {
    let name = materialcraft_eval::TOO_MANY_PIXELS;
    let bytes = package(&graph("Odd", &filter(1, name, &[], ""), &[("height", 1)]));
    assert!(matches!(maps(&bytes, [2, 2]), Err(Error::Draw(text)) if text.contains(name)));
}

#[test]
fn cancellation_between_drawing_and_channel_extraction_returns_no_map() {
    let mut graph = Graph::new("Packed");
    let node = graph.add_node("output", [0.0; 2]);
    let image = Image::filled(2, 2, Kind::Color, [0.25, 0.5, 0.75, 1.0]);
    let result = materialcraft_eval::NodeResult {
        outputs: std::sync::Arc::new(vec![materialcraft_eval::NodeOutput::Image(image)]),
        base: Default::default(),
        parameters: BTreeMap::new(),
        output_bases: None,
        error: None,
        key: 0,
        cached: false,
    };
    let mut cooked = materialcraft_eval::Cooked::default();
    cooked.nodes.insert(node, result);
    let outputs = BTreeMap::from([("roughness", MapOutput { node, channel: Some(1) })]);
    let mut maps = Maps::default();
    let cancel = AtomicBool::new(true);
    assert!(matches!(fill_maps(&graph, &cooked, outputs, &mut maps, Some(&cancel)), Err(Error::Canceled)));
    assert!(maps.roughness.is_none());
}

#[test]
fn a_failing_graph_seed_is_a_draw_error() {
    let graph = graph("Seed", &uniform(1, "1 1 1 1"), &[("height", 1)]).replace(
        "</graph>",
        &format!(r#"<baseParameters><parameter><name v="randomseed"/><relativeTo v="0"/><paramValue>{QUARTER}</paramValue></parameter></baseParameters></graph>"#),
    );
    let error = maps(&package(&graph), [2, 2]).unwrap_err();
    assert!(matches!(error, Error::Draw(text) if text.to_ascii_lowercase().contains("seed")));
}
