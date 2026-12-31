use super::read::read_sbs;
use super::sbs_read::SbsRead;
use base64::Engine as _;
use materialcraft_core::{Curve, FunctionGraph, MAX_SIZE_LOG2, MIN_SIZE_LOG2, Value};
use std::cell::Cell;

fn try_read(xml: &[u8]) -> crate::Result<SbsRead> {
    read_sbs(xml, "test.sbs", &|_| None, &Cell::new(1 << 20))
}

pub(super) fn read(xml: &[u8]) -> SbsRead {
    try_read(xml).unwrap()
}

fn filter_package(filter: &str, body: &str) -> String {
    format!(
        r#"<package><content><graph><identifier v="Graph"/><compNodes><compNode><uid v="1"/>
        <compImplementation><compFilter><filter v="{filter}"/>{body}</compFilter></compImplementation></compNode></compNodes></graph></content></package>"#
    )
}

fn embedded(bytes: &[u8]) -> String {
    use std::io::Write;

    let mut encoder = flate2::write::ZlibEncoder::new((bytes.len() as u32).to_be_bytes().to_vec(), flate2::Compression::default());
    encoder.write_all(bytes).unwrap();
    base64::engine::general_purpose::STANDARD.encode(encoder.finish().unwrap())
}

fn resource(name: &str, bytes: &[u8]) -> String {
    let data = embedded(bytes);
    format!(
        r#"<resource><identifier v="{name}"/><type v="bitmap"/><format v="png"/><source><binembedded><strdata v="{data}"/></binembedded></source></resource>"#
    )
}

#[test]
fn a_connectable_function_argument_keeps_its_default() {
    let xml = br#"<package><content><function><identifier v="ReadAmount"/><uid v="1"/><type v="256"/>
        <paraminputs><paraminput><identifier v="amount"/><uid v="2"/><isConnectable v="1"/>
        <type v="256"/><defaultValue><constantValueFloat1 v=".1875"/></defaultValue></paraminput></paraminputs>
        <paramValue><dynamicValue><rootnode v="3"/><paramNodes><paramNode><uid v="3"/><function v="get_float1"/>
        <type v="256"/><funcDatas><funcData><name v="get"/><constantValue><constantValueString v="amount"/>
        </constantValue></funcData></funcDatas></paramNode></paramNodes></dynamicValue></paramValue></function></content></package>"#;
    let graph = &read(xml).pkg.graphs[0];
    assert!(graph.exposed[0].connectable);
    assert_eq!(graph.input_value("amount"), Some(&Value::Float(0.1875)));
}

#[test]
fn shuffle_preserves_signed_channel_selectors() {
    for selector in [-2_i32, -1, 8, 9, 16, 255] {
        let parameters = format!(
            r#"<parameters><parameter><name v="channelred"/><paramValue><constantValueInt32 v="{selector}"/></paramValue></parameter></parameters>"#
        );
        let package = read(filter_package("shuffle", &parameters).as_bytes()).pkg;
        assert_eq!(package.graphs[0].nodes[0].params.get("red"), Some(&Value::Enum(selector as u32)), "selector {selector}");
    }
}

#[test]
fn saved_dot_outputs_load_as_incomplete_functions() {
    let xml = br#"<package><identifier v="Dots"/><content><function><identifier v="Incomplete"/>
      <paramValue><dynamicValue><rootnode v="2"/><paramNodes>
        <paramNode><uid v="1"/><function v="const_float1"/></paramNode>
        <paramNode><uid v="2"/><function v="passthrough"/><connections>
          <connection><identifier v="input"/><connRef v="1"/></connection>
        </connections></paramNode>
      </paramNodes></dynamicValue></paramValue></function></content></package>"#;
    let loaded = read(xml);
    let function = loaded.pkg.graphs.iter().find_map(|graph| graph.function.as_ref()).unwrap();
    assert_eq!(function.output, None);
    assert_eq!(function.nodes.len(), 2);
    assert_eq!(function.nodes[1].inputs, [Some(function.nodes[0].id)]);
}

#[test]
fn wires_keep_the_last_per_input_and_drop_cycles() {
    let node = |uid: u32, wires: &str| {
        format!(
            "<compNode><uid v=\"{uid}\"/><compOutputs><compOutput><uid v=\"{}\"/></compOutput></compOutputs><connections>{wires}</connections><compImplementation><compFilter><filter v=\"blend\"/></compFilter></compImplementation></compNode>",
            uid + 100
        )
    };

    let wire = |input: &str, from: u32| {
        format!("<connection><identifier v=\"{input}\"/><connRef v=\"{from}\"/><connRefOutput v=\"{}\"/></connection>", from + 100)
    };
    let xml = format!(
        "<package><content><graph><identifier v=\"G\"/><compNodes>{}{}{}{}</compNodes></graph></content></package>",
        node(1, ""),
        node(2, &format!("{}{}", wire("source", 1), wire("source", 4))),
        node(3, &wire("source", 2)),
        node(4, &wire("source", 3))
    );
    let read = read(xml.as_bytes());
    let graph = &read.pkg.graphs[0];

    // 2 takes 4 (the last wire), which closes 2 → 3 → 4 → 2, so one wire of that loop is dropped
    assert_eq!(graph.connections.len(), 2);
    assert!(graph.input_of(graph.nodes[1].id, "foreground").is_none_or(|c| c.from == graph.nodes[3].id));
    assert_eq!(graph.topo_order().len(), 4);
    assert!(read.warnings.iter().any(|w| w.contains("cycle")), "{:?}", read.warnings);
}

#[test]
fn hostile_input_is_an_error_or_a_warning_never_a_panic() {
    for bad in ["", "<package", "<notpackage/>", "<!DOCTYPE package [<!ENTITY x \"y\">]><package/>"] {
        assert!(try_read(bad.as_bytes()).is_err(), "{bad}");
    }
    assert!(try_read(b"\xff\xfe").is_err());

    for odd in [
        "<package><content><graph/></content></package>",
        "<package><content><graph><compNodes><compNode/><compNode><uid v=\"1\"/><compImplementation><compInstance/></compImplementation></compNode><compNode><uid v=\"1\"/></compNode></compNodes></graph></content></package>",
        "<package><content/><!-- materialcraft-package version=1 hash=0 data=AAAA --></package>",
    ] {
        assert!(read(odd.as_bytes()).pkg.resources.is_empty(), "{odd}");
    }

    let nested = read(
        b"<package><content><group><content><group><content><graph><identifier v=\"Deep\"/></graph></content></group></content></group><function><identifier v=\"f\"/></function><weird/></content></package>",
    );
    assert!(nested.pkg.graphs.iter().any(|graph| graph.name == "Deep"));
    assert!(nested.pkg.graphs.iter().any(|graph| graph.name == "f" && graph.function.is_some()));
    assert!(nested.warnings.iter().any(|warning| warning.contains("missing function body")));

    let clamped = read(b"<package><content><graph><options><option><name v=\"defaultParentSize\"/><value v=\"99999x-4\"/></option></options><compNodes><compNode><uid v=\"1\"/><connections><connection><identifier v=\"input1\"/><connRef v=\"1\"/><connRefOutput v=\"9\"/></connection></connections><compImplementation><compFilter><filter v=\"blur\"/><parameters><parameter><name v=\"outputsize\"/><relativeTo v=\"0\"/><paramValue><constantValueInt2 v=\"99999999999 nan\"/></paramValue></parameter><parameter><name v=\"intensity\"/><paramValue><constantValueFloat1 v=\"inf\"/></paramValue></parameter></parameters></compFilter></compImplementation></compNode></compNodes></graph></content></package>");
    assert_eq!(clamped.pkg.graphs[0].size, [MAX_SIZE_LOG2, MIN_SIZE_LOG2]);
    assert!(clamped.pkg.graphs[0].connections.is_empty(), "a self-wire is a cycle");
}

#[test]
fn damaged_and_outside_pictures_are_named_in_the_warnings() {
    let xml = br#"<package><content><resource><identifier v="r"/><source><binembedded><strdata v="////"/></binembedded></source></resource>
        <resource><identifier v="t"/><filepath v="../../etc/passwd"/></resource></content></package>"#;
    let read = read(xml);
    assert!(read.pkg.resources.iter().all(|resource| resource.bytes.is_empty()));
    assert!(read.warnings[0].contains("`r`") && read.warnings[0].contains("damaged"), "{:?}", read.warnings);
    assert!(read.warnings[1].contains("`t`") && read.warnings[1].contains("passwd"), "{:?}", read.warnings);
}

#[test]
fn linked_resources_load_through_the_callback() {
    let xml = b"<package><content><resource><identifier v=\"img\"/><type v=\"bitmap\"/><format v=\"png\"/><source><externalcopy><filename v=\"p.resources/img.png\"/></externalcopy></source></resource></content></package>";

    let found = read_sbs(xml, "p.sbs", &|path| (path == "p.resources/img.png").then(|| vec![1, 2, 3]), &Cell::new(9)).unwrap();
    assert_eq!(found.pkg.resources[0].bytes.as_slice(), &[1, 2, 3]);

    let missing = read(xml);
    assert!(missing.pkg.resources[0].bytes.is_empty());
    assert_eq!(missing.pkg.resources[0].source, "p.resources/img.png");
    assert!(missing.warnings.iter().any(|w| w.contains("img")), "{:?}", missing.warnings);
}

#[test]
fn duplicate_resource_identifiers_get_unique_names() {
    let resources = resource("img", b"x").repeat(2_000);
    let read = read(format!("<package><content>{resources}</content></package>").as_bytes());
    let names: std::collections::HashSet<&str> = read.pkg.resources.iter().map(|resource| resource.name.as_str()).collect();
    assert_eq!((names.len(), read.pkg.resources.len()), (2_000, 2_000), "resource names stay unique");
    assert_eq!(read.pkg.resources[0].name, "img");
    assert!(read.pkg.resources.iter().skip(1).all(|resource| resource.name.starts_with("img_")));
}

#[test]
fn pictures_stop_at_the_budget() {
    let xml = format!("<package><content>{}{}{}</content></package>", resource("a", &[7; 60]), resource("b", &[8; 60]), resource("c", &[9; 30]));
    let budget = Cell::new(100);
    let read = read_sbs(xml.as_bytes(), "x.sbs", &|_| None, &budget).unwrap();
    let sizes: Vec<_> = read.pkg.resources.iter().map(|resource| (resource.name.as_str(), resource.bytes.len())).collect();
    assert_eq!(sizes[0], ("a", 60));
    assert!(!sizes.contains(&("b", 60)), "{sizes:?}");
    assert!(read.warnings.iter().any(|warning| warning.contains("`b`")), "{:?}", read.warnings);
    assert!(budget.get() <= 40);
}

#[test]
fn native_function_fixture_retains_operation_types_and_ports() {
    let body = r#"<parameters><parameter><name v="function"/><paramValue><dynamicValue>
        <rootnode v="22"/><paramNodes>
          <paramNode><uid v="20"/><function v="const_int1"/><type v="16"/><funcDatas><funcData><name v="const_int1"/><constantValue><constantValueInt32 v="16777217"/></constantValue></funcData></funcDatas></paramNode>
          <paramNode><uid v="21"/><function v="const_int1"/><type v="16"/><funcDatas><funcData><name v="const_int1"/><constantValue><constantValueInt32 v="3"/></constantValue></funcData></funcDatas></paramNode>
          <paramNode><uid v="22"/><function v="add"/><type v="16"/><connections><connection><identifier v="a"/><connRef v="20"/></connection><connection><identifier v="b"/><connRef v="21"/></connection></connections></paramNode>
        </paramNodes>
      </dynamicValue></paramValue></parameter></parameters>"#;
    let read = read(filter_package("valueprocessor", body).as_bytes());
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    let Value::Function(function) = &read.pkg.graphs[0].nodes[0].params["function"] else { panic!("missing function") };
    let function: &FunctionGraph = function;

    assert_eq!(function.nodes[0].value, Some(Value::Int(16_777_217)));
    assert_eq!((function.nodes[2].op.as_str(), function.nodes[2].type_code), ("add", 16));
    assert_eq!(function.nodes[2].inputs, vec![Some(function.nodes[0].id), Some(function.nodes[1].id)]);
}

#[test]
fn distance_takes_gray_or_color_from_the_declared_output() {
    let xml = br#"<package><content><graph><identifier v="Distance outputs"/><compNodes>
        <compNode><uid v="10"/><compOutputs><compOutput><uid v="11"/><comptype v="1"/></compOutput></compOutputs>
        <compImplementation><compFilter><filter v="distance"/></compFilter></compImplementation></compNode>
        <compNode><uid v="20"/><compOutputs><compOutput><uid v="21"/><comptype v="2"/></compOutput></compOutputs>
        <compImplementation><compFilter><filter v="distance"/></compFilter></compImplementation></compNode>
        </compNodes></graph></content></package>"#;
    let package = read(xml).pkg;
    let colors: Vec<_> = package.graphs[0].nodes.iter().filter_map(|node| node.params.get("color_mode").and_then(Value::as_bool)).collect();
    assert_eq!(colors, [true, false]);
}

fn curve_cell(position: [f32; 2], left: [f32; 2], right: [f32; 2], flags: [bool; 3]) -> String {
    let mut parameters = String::new();
    for (name, [x, y]) in [("position", position), ("left", left), ("right", right)] {
        parameters.push_str(&format!(r#"<parameter><name v="{name}"/><paramValue><constantValueFloat2 v="{x} {y}"/></paramValue></parameter>"#));
    }
    for (name, flag) in ["isLeftBroken", "isRightBroken", "isLocked"].into_iter().zip(flags) {
        parameters
            .push_str(&format!(r#"<parameter><name v="{name}"/><paramValue><constantValueBool v="{}"/></paramValue></parameter>"#, u8::from(flag)));
    }
    format!("<paramsArrayCell><parameters>{parameters}</parameters></paramsArrayCell>")
}

fn curve(cells: &str) -> (Curve, Vec<String>) {
    let arrays =
        format!(r#"<paramsArrays><paramsArray><name v="curveluminance"/><paramsArrayCells>{cells}</paramsArrayCells></paramsArray></paramsArrays>"#);
    let read = read(filter_package("curve", &arrays).as_bytes());
    let Value::Curve(curve) = &read.pkg.graphs[0].nodes[0].params["curve"] else { panic!("missing curve") };
    (curve.clone(), read.warnings)
}

#[test]
fn curve_tables_keep_dormant_handles_their_flags_and_their_order() {
    let (curve_with_handles, _) = curve(
        &[
            curve_cell([0.0, 0.0625], [0.0, 0.0625], [0.1875, -0.25], [false, true, true]),
            curve_cell([1.0, 0.8125], [0.578125, 0.9375], [1.0, 0.8125], [false; 3]),
        ]
        .concat(),
    );
    assert_eq!(curve_with_handles.points[0].right, Some([0.1875, -0.25]));
    assert_eq!(curve_with_handles.segment(0).unwrap(), [[0.0, 0.0625], [0.0, 0.0625], [0.578125, 0.9375], [1.0, 0.8125]]);
    let first = &curve_with_handles.points[0];
    assert_eq!((first.left_broken, first.right_broken, first.locked), (false, true, true));

    let points = [[0.0, 0.25], [-0.0, 0.75]];
    let (signed_zero, _) = curve(&points.map(|point| curve_cell(point, point, point, [false; 3])).concat());
    let bits: Vec<_> = signed_zero.points.iter().map(|point| [point.x.to_bits(), point.y.to_bits()]).collect();
    assert_eq!(bits, points.map(|point| point.map(f32::to_bits)));
}

#[test]
fn a_curve_reads_at_most_4096_points() {
    let cell = "<paramsArrayCell/>";
    let (whole, warnings) = curve(&cell.repeat(4096));
    assert_eq!((whole.points.len(), warnings.len()), (4096, 0));
    let (cut, warnings) = curve(&cell.repeat(4097));
    assert_eq!((cut.points.len(), warnings.len()), (4096, 1), "{warnings:?}");
}

#[test]
fn a_pattern_reads_its_nodes_and_refuses_bad_links() {
    let pattern = |child: &str| {
        format!(
            r#"<paramsGraphs><paramsGraph><rootnode v="5"/><paramsGraphDatas><paramsGraphData><uid v="6"/><parameters>
            <parameter><name v="opacity"/><paramValue><constantValueFloat1 v="0.25"/></paramValue></parameter></parameters></paramsGraphData></paramsGraphDatas>
            <paramsGraphNodes><paramsGraphNode><uid v="5"/><type v="{}"/><data v="6"/><connections>{child}</connections></paramsGraphNode></paramsGraphNodes>
            </paramsGraph></paramsGraphs>"#,
            materialcraft_core::PatternNodeKind::Quadrant.native_id()
        )
    };
    let good = read(filter_package("fxmaps", &pattern("")).as_bytes());
    assert!(good.warnings.is_empty(), "{:?}", good.warnings);
    let Value::PatternGraph(graph) = &good.pkg.graphs[0].nodes[0].params["pattern"] else { panic!("missing pattern") };
    assert_eq!((graph.root, graph.nodes.len()), (Some(5), 1));
    assert_eq!(graph.nodes[0].parameters["opacity"], Value::Float(0.25));

    let bad = read(filter_package("fxmaps", &pattern(r#"<connection><identifier v="none"/><connRef v="5"/></connection>"#)).as_bytes());
    assert!(bad.warnings.iter().any(|warning| warning.starts_with("pattern graph:")), "{:?}", bad.warnings);
}

#[test]
fn shared_pattern_functions_use_one_document_node_budget() {
    let kind = materialcraft_core::PatternNodeKind::Quadrant.native_id();
    let pattern = format!(
        r#"<paramsGraphs><paramsGraph><rootnode v="5"/><paramsGraphDatas><paramsGraphData><uid v="6"/><parameters>
        <parameter><name v="opacity"/><paramValue><dynamicValue><rootnode v="1"/><paramNodes>
        <paramNode><uid v="1"/><function v="const_float1"/><type v="256"/></paramNode>
        </paramNodes></dynamicValue></paramValue></parameter></parameters></paramsGraphData></paramsGraphDatas>
        <paramsGraphNodes><paramsGraphNode><uid v="5"/><type v="{kind}"/><data v="6"/></paramsGraphNode>
        <paramsGraphNode><uid v="7"/><type v="{kind}"/><data v="6"/></paramsGraphNode></paramsGraphNodes></paramsGraph></paramsGraphs>"#
    );
    let node = |id| {
        format!(
            r#"<compNode><uid v="{id}"/><compImplementation><compFilter><filter v="fxmaps"/>{pattern}</compFilter></compImplementation></compNode>"#
        )
    };
    let xml = format!(r#"<package><content><graph><identifier v="Graph"/><compNodes>{}{}</compNodes></graph></content></package>"#, node(1), node(2));
    let read = |limit| super::read::read_with_pattern_limit(xml.as_bytes(), "test.sbs", &|_| None, &Cell::new(0), limit).unwrap();

    let exact = read(4);
    assert_eq!(exact.warnings.len(), 0);
    let clipped = read(3);
    assert_eq!(clipped.warnings, ["pattern graph: cloned pattern functions exceed the document node limit"]);
    let patterns = |read: &SbsRead| {
        read.pkg.graphs[0]
            .nodes
            .iter()
            .filter_map(|node| match node.params.get("pattern") {
                Some(Value::PatternGraph(pattern)) => Some(pattern.nodes.len()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(patterns(&exact), [2, 2]);
    assert_eq!(patterns(&clipped), [2]);
}

#[test]
fn an_unknown_output_uid_warns_and_uses_the_first_source_port() {
    let xml = br#"<package><content><graph><identifier v="Wires"/><compNodes>
        <compNode><uid v="1"/><compOutputs><compOutput><uid v="11"/></compOutput></compOutputs>
        <compImplementation><compFilter><filter v="uniform"/></compFilter></compImplementation></compNode>
        <compNode><uid v="2"/><connections><connection><identifier v="input1"/><connRef v="1"/><connRefOutput v="999"/></connection></connections>
        <compImplementation><compFilter><filter v="blur"/></compFilter></compImplementation></compNode>
        </compNodes></graph></content></package>"#;
    let read = read(xml);
    assert_eq!(read.warnings.len(), 1);
    assert!(read.warnings[0].contains("connRefOutput `999`"));
    let graph = &read.pkg.graphs[0];
    let wire = graph.input_of(graph.nodes[1].id, "input").unwrap();
    assert_eq!((wire.from, wire.from_port.as_str()), (graph.nodes[0].id, "output"));
}

#[test]
fn unknown_relative_to_warns_and_keeps_input_inheritance() {
    let xml = filter_package(
        "blur",
        r#"<parameters><parameter><name v="outputsize"/><relativeTo v="7"/>
        <paramValue><constantValueInt2 v="1 2"/></paramValue></parameter></parameters>"#,
    );
    let read = read(xml.as_bytes());
    assert_eq!(read.warnings.len(), 1);
    assert!(read.warnings[0].contains("relativeTo value `7`"));
    let base = &read.pkg.graphs[0].nodes[0].base;
    assert_eq!(base.size_mode, materialcraft_core::SizeMode::RelativeToInput);
    assert_eq!(base.size, [1, 2]);
}

#[test]
fn an_invalid_default_parent_size_warns_and_keeps_the_fallback_dimensions() {
    for (raw, expected) in [("broken", [10, 10]), ("3xbad", [3, 10]), ("99999x-4", [MAX_SIZE_LOG2, MIN_SIZE_LOG2])] {
        let xml = format!(
            r#"<package><content><graph><options><option><name v="defaultParentSize"/><value v="{raw}"/>
            </option></options></graph></content></package>"#
        );
        let read = read(xml.as_bytes());
        assert_eq!(read.pkg.graphs[0].size, expected);
        assert_eq!(read.warnings.len(), 1);
        assert!(read.warnings[0].contains("defaultParentSize"));
    }
}

#[test]
fn malformed_and_nonfinite_constants_warn_and_keep_the_numeric_fallback() {
    for raw in ["bad", "inf", "NaN"] {
        let xml = filter_package(
            "blur",
            &format!(
                r#"<parameters><parameter><name v="intensity"/>
            <paramValue><constantValueFloat1 v="{raw}"/></paramValue></parameter></parameters>"#
            ),
        );
        let read = read(xml.as_bytes());
        assert_eq!(read.pkg.graphs[0].nodes[0].params.get("intensity"), Some(&Value::Float(0.0)));
        assert_eq!(read.warnings.len(), 1);
        assert!(read.warnings[0].contains("constantValueFloat1"));
    }
}
