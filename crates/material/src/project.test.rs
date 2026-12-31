use super::{BTreeMap, Cell, EXTERNAL_PACKAGES, Package, ProjectArchive, Result, remap, sbs};
use materialcraft_core::Graph;

const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="2" height="2" fill="red"/></svg>"#;
const LIMIT: u64 = 1 << 20;

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = craft_zip::Writer::new();
    for (name, bytes) in entries {
        writer.add(name, bytes, craft_zip::Compression::Deflated).unwrap();
    }
    writer.finish().unwrap()
}

fn open(entries: &[(&str, &[u8])]) -> Result<sbs::SbsRead> {
    super::read(&zip(entries), "file", &Cell::new(LIMIT))
}

/// A document whose graph uses `graph` of the package `file`.
fn caller(name: &str, file: &str, graph: &str) -> String {
    format!(
        r#"<package><dependencies><dependency><filename v="{file}"/><uid v="2"/></dependency></dependencies><content><graph><identifier v="{name}"/>
        <compNodes><compNode><uid v="3"/><compImplementation><compInstance><path v="pkg:///{graph}?dependency=2"/></compInstance></compImplementation></compNode>
        </compNodes></graph></content></package>"#
    )
}

const SOURCE: &str =
    r#"<package><content><group><identifier v="Folder"/><content><graph><identifier v="Source"/></graph></content></group></content></package>"#;

#[test]
fn pictures_come_from_the_archive_only() {
    let xml = br#"<package><content><resource><identifier v="shape"/><type v="svg"/><filepath v="resources/shape.svg"/></resource>
        <resource><identifier v="sun"/><format v="surface"/><filepath v="old/sun.surface"/></resource>
        <resource><identifier v="out"/><filepath v="../outside.png"/></resource></content></package>"#;
    let read = open(&[("package.sbs", xml), ("resources/shape.svg", SVG), ("old/sun.surface", b"unknown container")]).unwrap();
    let bytes: Vec<_> = read.pkg.resources.iter().map(|resource| (resource.name.as_str(), resource.bytes.as_slice())).collect();
    assert_eq!(bytes, [("shape", SVG), ("sun", &[][..]), ("out", &[][..])]);
    assert_eq!(read.warnings.len(), 2, "{:?}", read.warnings);
}

#[test]
fn unsafe_ambiguous_and_truncated_archives_are_refused() {
    let xml = b"<package><content/></package>";
    for entries in [
        vec![("../escape", &b"x"[..]), ("p.sbs", &xml[..])],
        vec![("/absolute", &b"x"[..]), ("p.sbs", &xml[..])],
        vec![("p.sbs", &xml[..]), ("P.SBS", &xml[..])],
        vec![("p.sbs", &xml[..]), ("q.sbs", &xml[..])],
        vec![("nested/p.sbs", &xml[..])],
    ] {
        let mut writer = craft_zip::Writer::new();
        // The raw ZIP tests below also exercise names that the writer refuses.
        if entries.iter().all(|(name, bytes)| writer.add(name, bytes, craft_zip::Compression::Stored).is_ok()) {
            assert!(super::read(&writer.finish().unwrap(), "file", &Cell::new(LIMIT)).is_err(), "{entries:?}");
        }
    }
    let bytes = zip(&[("p.sbs", xml)]);
    for length in [0, 1, 4, bytes.len() / 2, bytes.len() - 1] {
        assert!(super::read(&bytes[..length], "file", &Cell::new(LIMIT)).is_err());
    }
}

#[test]
fn an_archive_that_unpacks_past_the_limit_is_refused() {
    let zeros = vec![0; LIMIT as usize + 1];
    assert!(open(&[("p.sbs", b"<package><content/></package>"), ("resources/zeros.bin", &zeros)]).is_err());
}

#[test]
fn unpacked_members_and_the_pictures_in_documents_share_one_budget() {
    let xml = b"<package><content/></package>";
    let budget = Cell::new(1000);
    super::read(&zip(&[("p.sbs", xml), ("resources/a.bin", &[0; 600])]), "file", &budget).unwrap();
    assert_eq!(budget.get(), 1000 - 600 - xml.len() as u64);
}

#[test]
fn a_picture_left_out_by_the_byte_limit_names_the_archive_member_once() {
    let xml = br#"<package><content>
        <resource><identifier v="first"/><type v="svg"/><filepath v="shape.svg"/></resource>
        <resource><identifier v="second"/><type v="svg"/><filepath v="shape.svg"/></resource>
        </content></package>"#;
    let bytes = zip(&[("p.sbs", xml), ("pictures/shape.svg", SVG)]);
    let budget = Cell::new((xml.len() + 2 * SVG.len() - 1) as u64);
    let read = super::read(&bytes, "file", &budget).unwrap();
    let limit_warnings: Vec<_> = read.warnings.iter().filter(|warning| warning.contains("unpacked byte limit")).map(String::as_str).collect();
    assert_eq!(limit_warnings, ["The unpacked byte limit left out archive member `pictures/shape.svg`"]);
    assert_eq!(read.pkg.resources.iter().map(|resource| resource.bytes.len()).collect::<Vec<_>>(), [0, 0]);
}

#[test]
fn a_picture_from_an_archive_in_the_archive_counts_against_the_budget() {
    let source = br#"<package><content><resource><identifier v="photo"/><type v="bitmap"/><filepath v="photo.png"/></resource></content></package>"#;
    let inner = zip(&[("q.sbs", source), ("photo.png", &[0; 5000])]);
    let root = br#"<package><dependencies><dependency><filename v="libs/inner.mcraft"/><uid v="2"/></dependency></dependencies><content><graph>
        <identifier v="Main"/><compNodes><compNode><uid v="3"/><compImplementation><compFilter><filter v="bitmap"/><parameters><parameter>
        <name v="bitmapresourcepath"/><paramValue><constantValueString v="pkg:///photo?dependency=2"/></paramValue></parameter></parameters>
        </compFilter></compImplementation></compNode></compNodes></graph></content></package>"#;
    let bytes = zip(&[("p.sbs", root), ("libs/inner.mcraft", &inner)]);
    let outer = (root.len() + inner.len()) as u64;
    let read = |extra: u64| {
        let budget = Cell::new(outer + extra);
        let read = super::read(&bytes, "file", &budget).unwrap();
        (read.pkg.resources.iter().map(|resource| resource.bytes.len()).max(), budget.get())
    };
    // The document gets a copy of the inner archive, and then its members are unpacked
    let needed = (inner.len() + source.len()) as u64 + 5000;
    assert_eq!(read(needed), (Some(5000), 0));
    assert_ne!(read(needed - 1).0, Some(5000));
}

#[test]
fn archived_packages_are_loaded_and_moved_graphs_are_found() {
    let root = caller("Main", "libs/source.sbs", "Folder/Source");
    let read = open(&[("package.sbs", root.as_bytes()), ("libs/source.sbs", SOURCE.as_bytes())]).unwrap();
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    let instance = read.pkg.graphs[0].instances().next().unwrap();
    assert_eq!(read.pkg.dependencies[&instance.package].graphs[0].sbs_path(), "Folder/Source");

    // The file has moved, and the graph is in another folder
    let root = caller("Main", "elsewhere/source.sbs", "Old/Source");
    let read = open(&[("package.sbs", root.as_bytes()), ("libs/source.sbs", SOURCE.as_bytes())]).unwrap();
    let instance = read.pkg.graphs[0].instances().next().unwrap();
    assert_eq!(instance.graph, "Folder/Source");
    assert!(read.pkg.dependencies.contains_key(&instance.package), "{}", instance.package);
}

#[test]
fn missing_and_outside_packages_are_warnings() {
    let root = caller("Main", "libs/source.sbs", "Source");
    let missing = open(&[("package.sbs", root.as_bytes())]).unwrap();
    assert!(missing.warnings.iter().any(|warning| warning.contains("libs/source.sbs")), "{:?}", missing.warnings);

    let marked = [root.as_bytes(), EXTERNAL_PACKAGES].concat();
    let outside = open(&[("package.sbs", &marked), ("libs/source.sbs", SOURCE.as_bytes())]).unwrap();
    assert!(outside.warnings.iter().any(|warning| warning.contains("outside the file")), "{:?}", outside.warnings);
    assert!(outside.pkg.dependencies.keys().all(|name| !name.contains("source")));
}

#[test]
fn packages_that_use_each_other_are_loaded_once() {
    let first = caller("Main", "b.sbs", "Other");
    let second = caller("Other", "../package.sbs", "Main");
    let read = open(&[("package.sbs", first.as_bytes()), ("b.sbs", second.replace("../", "").as_bytes())]);
    // Two documents at the root are refused, so the second one is in a folder
    assert!(read.is_err());
    let first = first.replace("b.sbs", "libs/b.sbs");
    let read = open(&[("package.sbs", first.as_bytes()), ("libs/b.sbs", second.as_bytes())]).unwrap();
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    assert_eq!(read.pkg.dependencies.len(), 2);
}

#[test]
fn renaming_without_links_shares_the_graphs() {
    let mut document = Package::new("Material");
    let mut graph = Graph::new("Surface");
    graph.add_node("uniform", [0.0; 2]);
    document.graphs.push(graph);
    let mut snapshot = document.clone();

    remap(&mut snapshot, &BTreeMap::new());
    remap(&mut snapshot, &BTreeMap::from([("external.sbs".into(), "resources/1.sbs".into())]));

    assert!(document.graphs[0].weak_snapshot().ptr_eq(&snapshot.graphs[0].weak_snapshot()));
}

#[test]
fn invalid_member_names_in_zip_bytes_are_refused() {
    let xml = b"<package><content/></package>";
    let clean = zip(&[("p.sbs", xml), ("xx/escape", b"x")]);
    assert_eq!(ProjectArchive::open(&clean, LIMIT).unwrap().root_xml(LIMIT).unwrap(), xml);
    for invalid in [b"../escape", b"/absolute", b"xx\\escape"] {
        let mut bytes = clean.clone();
        let offsets: Vec<_> = bytes.windows(invalid.len()).enumerate().filter_map(|(i, name)| (name == b"xx/escape").then_some(i)).collect();
        assert_eq!(offsets.len(), 2);
        for offset in offsets {
            bytes[offset..offset + invalid.len()].copy_from_slice(invalid);
        }
        assert!(matches!(ProjectArchive::open(&bytes, LIMIT), Err(crate::FormatError::BadPackage(_))));
    }
}

fn zip_with_unix_mode(mut bytes: Vec<u8>, mode: u32) -> Option<Vec<u8>> {
    let central = bytes.windows(4).position(|marker| marker == b"PK\x01\x02")?;
    bytes[central + 5] = 3;
    bytes[central + 38..central + 42].copy_from_slice(&(mode << 16).to_le_bytes());
    Some(bytes)
}

#[test]
fn symlinks_in_zip_bytes_are_refused() {
    let clean = zip(&[("link", b"/outside"), ("p.sbs", b"<package><content/></package>")]);
    assert_eq!(ProjectArchive::open(&clean, LIMIT).unwrap().read_root_resource("link", LIMIT).unwrap().as_deref(), Some(&b"/outside"[..]));
    let symlink = zip_with_unix_mode(clean, 0o120777).unwrap();
    assert!(matches!(ProjectArchive::open(&symlink, LIMIT), Err(crate::FormatError::BadPackage(text)) if text.contains("link")));
}

#[test]
fn a_zip_directory_named_like_a_root_document_is_not_a_document() {
    let xml = b"<package><content/></package>";
    let only_directory = zip_with_unix_mode(zip(&[("folder.sbs", b"")]), 0o040755).unwrap();
    assert!(matches!(ProjectArchive::open(&only_directory, LIMIT), Err(crate::FormatError::BadPackage(text)) if text.contains("exactly one")));
    let with_document = zip_with_unix_mode(zip(&[("folder.sbs", b""), ("p.sbs", xml)]), 0o040755).unwrap();
    assert_eq!(ProjectArchive::open(&with_document, LIMIT).unwrap().root_xml(LIMIT).unwrap(), xml);
}

#[test]
fn the_archive_and_an_embedded_picture_share_the_exact_allowance() {
    let data = craft_sbs::embedded::encode(SVG).unwrap();
    let xml = format!(
        r#"<package><content><resource><identifier v="shape"/><type v="svg"/><format v="svg"/>
        <source><binembedded><strdata v="{data}"/></binembedded></source></resource></content></package>"#
    );
    let other = b"extra";
    let bytes = zip(&[("p.sbs", xml.as_bytes()), ("extra.bin", other)]);
    let exact = (xml.len() + other.len() + SVG.len()) as u64;

    let budget = Cell::new(exact);
    let loaded = super::read(&bytes, "file", &budget).unwrap();
    assert_eq!(loaded.pkg.resources[0].bytes.as_slice(), SVG);
    assert_eq!(budget.get(), 0);

    let budget = Cell::new(exact - 1);
    let short = super::read(&bytes, "file", &budget).unwrap();
    assert_eq!(short.pkg.resources.len(), 0);
    assert_eq!(budget.get(), SVG.len() as u64 - 1);
    assert_eq!(short.warnings.len(), 1);
    assert!(short.warnings[0].contains("shape"));
}
