//! Recover graph references by identifier within a known source package.
use materialcraft_core::{Graph, GraphInstance, Package};
use std::collections::BTreeMap;

fn instances(graph: &Graph) -> impl Iterator<Item = (&GraphInstance, bool)> {
    let material = graph.nodes.iter().filter_map(|node| node.instance.as_ref()).map(|instance| (instance, false));
    let functions = graph.functions().flat_map(|function| &function.nodes).filter_map(|node| node.instance.as_ref()).map(|instance| (instance, true));
    material.chain(functions)
}

fn matching_graph<'a>(source: &'a Package, requested: &str, is_function: bool) -> Option<&'a Graph> {
    let (folder, name) = requested.rsplit_once('/').unwrap_or(("", requested));
    let mut matches = source.graphs.iter().filter(|graph| graph.name == name);
    let first = matches.next()?;
    let matched = if first.folder == folder {
        first
    } else if let Some(second) = matches.next() {
        // A saved full path wins even when another folder contains the same identifier
        std::iter::once(second).chain(matches).find(|graph| graph.folder == folder)?
    } else {
        first
    };

    (matched.function.is_some() == is_function).then_some(matched)
}

/// A substitute package must account for every instance that referred to the missing file.
pub fn accepts(caller: &Package, missing: &str, source: &Package) -> bool {
    let mut required = caller.graphs.iter().flat_map(instances).filter(|(instance, _)| instance.package == missing).peekable();
    required.peek().is_some() && required.all(|(instance, is_function)| matching_graph(source, &instance.graph, is_function).is_some())
}

/// Return a corrected caller only if a package or graph moved. The lookup stays in the caller's namespace.
pub fn reconnect<'a>(
    caller: &Package,
    moved: &BTreeMap<String, String>,
    lookup: impl Fn(&str) -> Option<&'a Package>,
    warnings: &mut Vec<String>,
) -> Option<Package> {
    // Inspect borrowed instances first so unchanged snapshots keep sharing all graph storage
    let mut repairs = BTreeMap::<bool, BTreeMap<&str, BTreeMap<&str, String>>>::new();
    let mut checked = std::collections::BTreeSet::new();
    for (instance, is_function) in caller.graphs.iter().flat_map(instances) {
        let file = moved.get(&instance.package).unwrap_or(&instance.package);
        let Some(source) = lookup(file) else { continue };
        if !checked.insert((&instance.package, &instance.graph, is_function)) {
            continue;
        }

        let Some(graph) = matching_graph(source, &instance.graph, is_function) else {
            warnings.push(format!("Could not resolve graph `{}` in `{file}`. The instance is disconnected.", instance.graph));
            continue;
        };

        let path = graph.sbs_path();
        if instance.graph != path {
            repairs.entry(is_function).or_default().entry(&instance.package).or_default().insert(&instance.graph, path);
        }
    }

    if repairs.is_empty() && moved.is_empty() {
        return None;
    }

    let mut repaired = caller.clone();
    if !repairs.is_empty() {
        let repaired_path = |instance: &GraphInstance, is_function| repairs.get(&is_function)?.get(instance.package.as_str())?.get(instance.graph.as_str());
        let repair_instance = |instance: &mut GraphInstance, is_function| {
            if let Some(path) = repaired_path(instance, is_function) {
                instance.graph.clone_from(path);
            }
        };

        for graph in &mut repaired.graphs {
            if !instances(graph).any(|(instance, is_function)| repaired_path(instance, is_function).is_some()) {
                continue;
            }

            for instance in graph.nodes.iter_mut().filter_map(|node| node.instance.as_mut()) {
                repair_instance(instance, false);
            }
            for instance in graph.functions_mut().flat_map(|function| &mut function.nodes).filter_map(|node| node.instance.as_mut()) {
                repair_instance(instance, true);
            }
        }
    }

    super::remap(&mut repaired, moved, "");
    Some(repaired)
}
