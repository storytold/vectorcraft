use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{PathData, Point};
use serde::Deserialize;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_svg::source::{
    DECIMALS, MAX_BYTES, Projection, SourceChanges, SourceEdit, SourcePatch, changes_with_ids, check_opacity_projection, project_within,
    replay_changes, retain_ids, source_path_data,
};

use super::{CommandSpec, Result, Session, bad, cmd, has_doc};
use crate::session::EditValidation;

const QUERY: &str = "document.svgSource";
const EDIT: &str = "document.editSvgSource";
const NO_SCOPE: &str = "the system gave no random numbers when VectorCraft started, so an edit can't be matched to its drawing";
const OTHER_DRAWING: &str = "This SVG Source action belongs to its original open drawing";

/// Drafts and recordings belong to the original open drawing. The scope is absent when the system gives no random numbers.
fn action_scope() -> Option<String> {
    super::clipboard::process_tag().map(|tag| format!("{tag:016x}"))
}

fn require_scope<T>(cmd: &str, scope: Option<T>) -> Result<T> {
    scope.ok_or_else(|| crate::EngineError::Disabled(cmd.into(), NO_SCOPE.into()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedEdit {
    scope: Option<String>,
    uid: u64,
    reverts: u64,
    targets: BTreeMap<NodeId, u64>,
    patches: Vec<SourcePatch>,
    #[serde(default)]
    peer_paths: PeerPaths,
    #[serde(default)]
    peer_opacities: PeerOpacities,
    #[serde(default)]
    global_edit: bool,
}

/// Paths that Global Edit changed, with their SVG Source path data, or `None` for a removed path.
type PeerPaths = BTreeMap<NodeId, Option<String>>;
type PeerOpacities = BTreeMap<NodeId, Option<f32>>;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "document.svgSource", "SVG Source", [], None, "{} returns editable SVG for the current document → {uid, revision, identity, source, warnings}. warnings lists in English what the SVG does not keep of the drawing, and is empty when there is nothing to report. The command returns an error when the system gives no random numbers.", has_doc, query),
        cmd!(
            "document.editSvgSource",
            "Edit SVG Source",
            [],
            None,
            "{uid, revision, identity, source, baseSource?} or {recorded} edits existing objects' SVG IDs, classes, opacity and ordinary path data as one undo step. Opacity can be edited from 0 to 1 or 0% to 100% on an object that shows its native opacity; removing the attribute restores full opacity. The opacity is on the object's own element, marked data-vc-source-node with its node ID, or, when shadows, glows, blurs, feathers or an SVG filter applied to the object itself are written as filters, on the filter group marked data-vc-source-opacity with its node ID. Effects applied to a single fill or stroke do not move it.Only drafts require identity. Get the revision, identity and source from document.svgSource. With an older revision, identity must still match and baseSource must exactly match the current unedited SVG; it must be text whenever it is given (null is none). The vectorcraft-id- prefix is reserved. ID edits that would break a link within the drawing are rejected. Layer Names exports preserve explicit IDs that look like Unique export IDs when reopened. A draft can assign up to 128 classes per object, each up to 256 bytes. SVG import keeps up to 128 distinct classes per element. Synthetic text outlines have no editable path marker. A d value that changes only whitespace, separators or number spelling leaves the native path unchanged. Invalid XML or unsupported changes leave the art unchanged. Global Edit refuses changes that would overwrite an explicit path edit at SVG Source's seven-decimal precision or an explicit opacity edit. It checks drafts before pixel alignment and checks drafts and Actions after geometry updates, including pixel alignment, Objects on Path placement, and connector routing. Actions record SVG Source edits only when the document changes. Actions reapply submitted path geometry even when pixel alignment restored the edited path but a matching object changed. Replay returns an error and leaves the art unchanged if an edited path or a path changed by Global Edit in the recording differs from the recorded result at SVG Source precision, if Global Edit was on in the recording and changes or removes a path that it left unchanged there, such as a connector route, or if the recorded opacity edits and their Global Edit results differ. The recorded form plays the edits kept by Actions on their original open drawing → {changed}. The command returns an error when the system gives no random numbers.",
            has_doc,
            edit
        ),
    ]
}

fn encode(st: &crate::DocState, cmd: &str) -> Result<Projection> {
    let params = json!({"svg":{"images":"link"}});
    super::fileio::check_linked_scripts(cmd, "svg", st, &params)?;
    super::fileio::check_svg_source_images(cmd, st)?;
    checked_projection(&st.doc, cmd)
}

/// The SVG Source of `doc`. A deeply nested document gets the room that its recursion needs
/// ([`super::rasterfx::on_deep_stack_for_svg_with_files`]).
fn checked_projection(doc: &Document, cmd: &str) -> Result<Projection> {
    super::rasterfx::on_deep_stack_for_svg_with_files(doc, || project_within(doc, MAX_BYTES)).map_err(|_| bad(cmd, "SVG Source is limited to 1 MiB"))
}

fn query(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let identity = require_scope(QUERY, st.svg_source_draft_identity())?;
    let Projection { source, warnings, .. } = encode(st, QUERY)?;
    Ok(json!({"uid":st.uid,"revision":st.revision,"identity":identity,"source":source,"warnings":warnings}))
}

impl crate::DocState {
    /// Checks whether the draft or patch identifies this document.
    /// Returns an error when the system gives no random numbers.
    pub(super) fn has_draft_identity(&self, cmd: &str, identity: Option<&str>) -> Result<bool> {
        let current = require_scope(cmd, self.svg_source_draft_identity())?;
        Ok(identity == Some(current.as_str()))
    }

    /// Identifies an SVG Source draft's node IDs across document replacements and rollbacks.
    /// Returns `None` when the system gives no random numbers.
    pub fn svg_source_draft_identity(&self) -> Option<String> {
        let scope = action_scope()?;
        Some(format!("{scope}:{}:{}:{}:{}", self.uid, self.reverts, self.history_restores, self.rollbacks))
    }
}

fn edit(s: &mut Session, p: &Value) -> Result<Value> {
    if let Some(recorded) = p.get("recorded") {
        if ["uid", "revision", "identity", "source", "baseSource"].iter().all(|key| p.get(key).is_none()) {
            return edit_recorded(s, recorded);
        }
        if !s.replaying() {
            return Err(bad(EDIT, "Use either the current SVG Source draft or a recorded edit"));
        }
    }
    let st = s.doc()?;
    let stale = || bad(EDIT, "The document changed. Refresh SVG Source before editing.");
    let revision = p.get("revision").and_then(Value::as_u64).filter(|r| *r <= st.revision).ok_or_else(stale)?;
    let rebasing = revision != st.revision;
    if p.get("uid").and_then(Value::as_u64) != Some(st.uid) || !st.has_draft_identity(EDIT, p.get("identity").and_then(Value::as_str))? {
        return Err(stale());
    }
    let source = p.get("source").and_then(Value::as_str).ok_or_else(|| bad(EDIT, "SVG Source must be text"))?;
    if p.get("baseSource").is_some_and(|base| !base.is_string() && !base.is_null()) {
        return Err(bad(EDIT, "`baseSource` must be text"));
    }
    let old = encode(st, EDIT)?;
    if rebasing && p.get("baseSource").and_then(Value::as_str) != Some(old.source.as_str()) {
        return Err(stale());
    }
    let changes = changes_with_ids(&old.source, source).map_err(|e| bad(EDIT, e))?;
    let SourceChanges { edits, ids, mut patches } = changes;
    let global_edit = st.global_edit.is_some();
    let (changed, peer_paths, peer_opacities) = apply_changes(s, &old, edits, ids, &patches, None)?;
    if changed == 0 {
        return Ok(json!({"changed":0}));
    }
    if s.previewing {
        s.note_journal("baseSource", Value::String(old.source));
    }
    let st = s.doc_mut()?;
    for patch in &mut patches {
        patch.capture_committed_path(&st.doc);
    }
    let targets: BTreeMap<_, _> = patches
        .iter()
        .map(|patch| patch.node)
        .chain(peer_paths.keys().copied())
        .chain(peer_opacities.keys().copied())
        .map(|node| {
            let stamp = *st.svg_source_targets.entry(node).or_insert(st.revision);
            (node, stamp)
        })
        .collect();
    let recorded = json!({
        "scope": action_scope(), "uid": st.uid, "reverts": st.reverts,
        "targets": targets, "patches": patches, "peer_paths": peer_paths, "peer_opacities": peer_opacities, "global_edit": global_edit
    });
    s.note_journal("recorded", recorded);
    Ok(json!({"changed":changed}))
}

fn edit_recorded(s: &mut Session, value: &Value) -> Result<Value> {
    let recorded = RecordedEdit::deserialize(value).map_err(|e| bad(EDIT, e.to_string()))?;
    let st = s.doc()?;
    let scope = require_scope(EDIT, action_scope())?;
    if recorded.scope.as_deref() != Some(scope.as_str()) || recorded.uid != st.uid || recorded.reverts != st.reverts {
        return Err(bad(EDIT, OTHER_DRAWING));
    }
    if recorded.patches.iter().map(|patch| patch.node).chain(recorded.peer_paths.keys().copied()).chain(recorded.peer_opacities.keys().copied()).any(
        |node| {
            let expected = recorded.targets.get(&node);
            expected.is_none() || st.svg_source_targets.get(&node) != expected
        },
    ) {
        return Err(bad(EDIT, "A recorded SVG Source object is missing"));
    }
    let old = encode(st, EDIT)?;
    let changes = replay_changes(&old.source, &recorded.patches).map_err(|e| bad(EDIT, e))?;
    // Keep path validation for patches that replay did not need to write into the draft.
    let recorded_peers = RecordedPeers { paths: &recorded.peer_paths, opacities: &recorded.peer_opacities, global_edit: recorded.global_edit };
    let (changed, _, _) = apply_changes(s, &old, changes.edits, changes.ids, &recorded.patches, Some(recorded_peers))?;
    Ok(json!({"changed":changed}))
}

/// What a recorded edit expects of Global Edit on replay.
#[derive(Clone, Copy)]
struct RecordedPeers<'a> {
    /// The paths Global Edit changed in the recording.
    paths: &'a PeerPaths,
    opacities: &'a PeerOpacities,
    /// Whether Global Edit was on in the recording. Only then must replay change no other path.
    global_edit: bool,
}

fn check_recorded_paths(doc: &Document, patches: &[SourcePatch], peer_paths: &PeerPaths) -> Result<()> {
    if patches.iter().any(|patch| !patch.matches_committed_path(doc)) {
        return Err(recorded_path_mismatch());
    }
    if peer_paths.is_empty() {
        return Ok(());
    }
    let paths = paths_by_id(doc, |id| peer_paths.contains_key(&id));
    if peer_paths.iter().any(|(id, expected)| paths.get(id).copied().flatten().map(source_path_data) != *expected) {
        return Err(recorded_path_mismatch());
    }
    Ok(())
}

fn check_recorded_opacities(doc: &Document, patches: &[SourcePatch], peer_opacities: &PeerOpacities) -> Result<()> {
    let targets: HashSet<_> = patches.iter().filter_map(SourcePatch::opacity_target).collect();
    if targets.is_empty() && peer_opacities.is_empty() {
        return Ok(());
    }
    let actual = opacities_by_id(doc, |id| targets.contains(&id) || peer_opacities.contains_key(&id));
    if patches.iter().any(|patch| !patch.matches_committed_opacity(actual.get(&patch.node).copied()))
        || peer_opacities.iter().any(|(id, expected)| actual.get(id).copied() != *expected)
    {
        return Err(opacity_mismatch());
    }
    Ok(())
}

fn opacities_by_id(doc: &Document, wanted: impl Fn(NodeId) -> bool) -> HashMap<NodeId, f32> {
    let mut opacities = HashMap::new();
    doc.walk(|node| {
        if wanted(node.id) {
            opacities.entry(node.id).or_insert(node.opacity);
        }
    });
    opacities
}

fn opacity_mismatch() -> crate::EngineError {
    bad(EDIT, "SVG Source would produce a different opacity from the edit or recording")
}

/// The path data of the `wanted` nodes, from one walk of the drawing. [`Document::node`] walks the
/// whole drawing for every ID that is no longer there. As there, the first node with an ID counts.
fn paths_by_id(doc: &Document, wanted: impl Fn(NodeId) -> bool) -> HashMap<NodeId, Option<&PathData>> {
    let mut paths = HashMap::new();
    doc.walk(|node| {
        if wanted(node.id) {
            paths.entry(node.id).or_insert_with(|| node.path_data());
        }
    });
    paths
}

fn recorded_path_mismatch() -> crate::EngineError {
    bad(EDIT, "Replaying SVG Source would produce a different path from the recording")
}

fn same_outline(a: Option<&PathData>, b: Option<&PathData>) -> bool {
    let Some((a, b)) = a.zip(b) else { return false };
    let tolerance = 0.5 * 10.0_f64.powi(-i32::from(DECIMALS));
    let close = |p: Point, q: Point| (p.x - q.x).abs() <= tolerance && (p.y - q.y).abs() <= tolerance;
    a.subpaths.len() == b.subpaths.len()
        && a.subpaths.iter().zip(&b.subpaths).all(|(a, b)| {
            a.closed == b.closed
                && a.anchors.len() == b.anchors.len()
                && a.anchors.iter().zip(&b.anchors).all(|(a, b)| {
                    a.kind == b.kind
                        && (a.h_in == a.p) == (b.h_in == b.p)
                        && (a.h_out == a.p) == (b.h_out == b.p)
                        && close(a.p, b.p)
                        && close(a.h_in, b.h_in)
                        && close(a.h_out, b.h_out)
                })
        })
}

fn global_edit_path_conflict() -> crate::EngineError {
    bad(EDIT, "Global Edit would overwrite an explicit SVG Source path edit")
}

fn check_global_edit_outline(peer: &Node, replacement: &Node, explicit_paths: &HashSet<NodeId>) -> Result<()> {
    // The replacement root still has the model's ID. Its children have already been renumbered.
    if explicit_paths.contains(&peer.id) && !same_outline(peer.path_data(), replacement.path_data()) {
        return Err(global_edit_path_conflict());
    }
    if peer.children().is_some() && !explicit_paths.is_empty() {
        let mut protected = HashMap::new();
        peer.walk(&mut |node| {
            if node.id != peer.id && explicit_paths.contains(&node.id) {
                protected.insert(node.id, node.path_data());
            }
        });
        replacement.walk(&mut |node| {
            if node.id != replacement.id && protected.get(&node.id).is_some_and(|path| same_outline(*path, node.path_data())) {
                protected.remove(&node.id);
            }
        });
        if !protected.is_empty() {
            return Err(global_edit_path_conflict());
        }
    }
    Ok(())
}

fn apply_changes(
    s: &mut Session,
    old: &Projection,
    edits: Vec<SourceEdit>,
    ids: Option<HashMap<NodeId, Option<String>>>,
    patches: &[SourcePatch],
    recorded_peers: Option<RecordedPeers<'_>>,
) -> Result<(usize, PeerPaths, PeerOpacities)> {
    if edits.is_empty() {
        if let Some(recorded) = recorded_peers {
            check_recorded_paths(&s.doc()?.doc, patches, recorded.paths)?;
            check_recorded_opacities(&s.doc()?.doc, patches, recorded.opacities)?;
            check_opacity_projection(&old.source, patches).map_err(|error| bad(EDIT, error))?;
        }
        return Ok((0, BTreeMap::new(), BTreeMap::new()));
    }
    let st = s.doc()?;
    let editable = st.doc.editable();
    for change in &edits {
        let node = st.doc.node(change.node).filter(|n| editable(n.id)).ok_or_else(|| bad(EDIT, "An edited SVG object is locked or hidden"))?;
        if let Some(edit) = &change.path
            && (!matches!(&node.kind, NodeKind::Path { path, live: None, guide: false, clipping: false, .. } if edit.matches_native(path))
                || !node.appearance.effects.is_empty())
        {
            return Err(bad(EDIT, "Path data can be edited only on ordinary paths that show their native geometry"));
        }
        if let Some(edit) = &change.opacity
            && !edit.matches_native(node.opacity)
        {
            return Err(bad(EDIT, "Opacity can be edited only on objects that show their native opacity"));
        }
    }
    let global_edit = st.global_edit.is_some();
    let explicit_paths = if global_edit { patches.iter().filter_map(SourcePatch::path_target).collect() } else { HashSet::new() };
    let explicit_opacities: HashSet<_> = patches.iter().filter_map(SourcePatch::opacity_target).collect();
    let explicit_edit = OnceCell::new();
    let count = edits.len();
    let changed = Cell::new(0);
    let peer_paths = OnceCell::new();
    let peer_opacities = OnceCell::new();
    drop(editable);
    s.edit_validated(
        "Edit SVG Source",
        |doc, selection| {
            for edit in edits {
                let node = doc.node_mut(edit.node).ok_or_else(|| bad(EDIT, "An edited object disappeared"))?;
                if let Some(opacity) = edit.opacity {
                    node.opacity = opacity.value;
                }
                if let Some(path) = edit.path {
                    let slot = node.path_data_mut().ok_or_else(|| bad(EDIT, "The edited object is not a path"))?;
                    *slot = path.path;
                    selection.select_path_whole(edit.node);
                }
                if edit.id.is_some() || edit.class.is_some() {
                    let mut extras = node.extras_mut();
                    let attributes = extras.attrs.get_or_insert_with(Default::default);
                    if let Some(id) = edit.id {
                        attributes.svg_id = Some(id);
                    }
                    if let Some(classes) = edit.class {
                        attributes.classes = classes;
                    }
                }
            }
            if let Some(ids) = &ids {
                retain_ids(doc, ids, &old.assigned_ids).map_err(|error| bad(EDIT, error))?;
            }
            if !explicit_paths.is_empty() || (global_edit && !explicit_opacities.is_empty()) {
                let _ = explicit_edit.get_or_init(|| (Arc::new(doc.clone()), selection.clone()));
            }
            Ok(())
        },
        |stage| match stage {
            EditValidation::GlobalEditOutline { peer, replacement } if recorded_peers.is_none() => {
                check_global_edit_outline(peer, replacement, &explicit_paths)
            }
            EditValidation::GlobalEditOutline { .. } | EditValidation::OutOfRange { .. } => Ok(()),
            EditValidation::BeforeCommit { before, doc, refresh_explicit, commit } => {
                let expected = match explicit_edit.get() {
                    Some((explicit_doc, selection)) => Some(refresh_explicit(explicit_doc.clone(), selection.clone())?),
                    None => None,
                };
                if let Some(expected) = &expected {
                    for &id in &explicit_paths {
                        let expected_path = expected.node(id).and_then(Node::path_data);
                        let actual_path = doc.node(id).and_then(Node::path_data);
                        if !same_outline(expected_path, actual_path) {
                            return Err(global_edit_path_conflict());
                        }
                    }
                }
                let projection = checked_projection(doc, EDIT)?;
                check_opacity_projection(&projection.source, patches).map_err(|error| bad(EDIT, error))?;
                let no_peers = PeerOpacities::new();
                check_recorded_opacities(doc, patches, recorded_peers.map_or(&no_peers, |recorded| recorded.opacities))?;
                let changed_by_global_edit = || {
                    if global_edit {
                        global_edit_paths(before, expected.as_deref().unwrap_or(before), doc, &explicit_paths)
                    } else {
                        PeerPaths::new()
                    }
                };
                let opacities_changed_by_global_edit = || {
                    if global_edit && !explicit_opacities.is_empty() {
                        global_edit_opacities(before, expected.as_deref().unwrap_or(before), doc, &explicit_opacities)
                    } else {
                        PeerOpacities::new()
                    }
                };
                if let Some(recorded) = recorded_peers {
                    check_recorded_paths(doc, patches, recorded.paths)?;
                    // Global Edit can now reach paths that it left unchanged in the recording.
                    if recorded.global_edit && changed_by_global_edit().keys().any(|id| !recorded.paths.contains_key(id)) {
                        return Err(recorded_path_mismatch());
                    }
                    if opacities_changed_by_global_edit().keys().any(|id| !recorded.opacities.contains_key(id)) {
                        return Err(opacity_mismatch());
                    }
                }
                *commit = doc != before;
                if *commit {
                    changed.set(count);
                    if recorded_peers.is_none() {
                        let _ = peer_paths.set(changed_by_global_edit());
                        let _ = peer_opacities.set(opacities_changed_by_global_edit());
                    }
                }
                Ok(())
            }
        },
    )?;
    Ok((changed.get(), peer_paths.into_inner().unwrap_or_default(), peer_opacities.into_inner().unwrap_or_default()))
}

fn global_edit_opacities(before: &Document, expected: &Document, doc: &Document, explicit_opacities: &HashSet<NodeId>) -> PeerOpacities {
    let wanted = |id| !explicit_opacities.contains(&id);
    let (expected, actual) = (opacities_by_id(expected, wanted), opacities_by_id(doc, wanted));
    let mut opacities = PeerOpacities::new();
    before.walk(|node| {
        if wanted(node.id) {
            let opacity = actual.get(&node.id).copied();
            if expected.get(&node.id).copied() != opacity {
                opacities.insert(node.id, opacity);
            }
        }
    });
    opacities
}

/// The paths that existed before the edit and that Global Edit changed or removed: those that differ
/// from `expected`, the document with only the explicit edits. This includes paths that follow a
/// matching object, such as connector routes. Paths the edit creates have new IDs on each replay and
/// are not listed.
fn global_edit_paths(before: &Document, expected: &Document, doc: &Document, explicit_paths: &HashSet<NodeId>) -> PeerPaths {
    let mut paths = BTreeMap::new();
    let wanted = |id| !explicit_paths.contains(&id);
    let (expected, actual) = (paths_by_id(expected, wanted), paths_by_id(doc, wanted));
    before.walk(|node| {
        if node.path_data().is_some() && !explicit_paths.contains(&node.id) {
            let actual = actual.get(&node.id).copied().flatten();
            if expected.get(&node.id).copied().flatten() != actual {
                paths.insert(node.id, actual.map(source_path_data));
            }
        }
    });
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_svg::ExportOptions;

    fn editing_session() -> Session {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 120, "height": 100})).unwrap();
        session
    }

    fn apply_source(session: &mut Session, original: &Value, draft: String) -> Value {
        session
            .execute(EDIT, &json!({"uid": original["uid"], "revision": original["revision"], "identity": original["identity"], "source": draft}))
            .unwrap()
    }

    fn add_named_path(session: &mut Session, name: &str, svg_id: Option<&str>) -> NodeId {
        let node = session.execute("path.create", &json!({"d": "M10 10 C20 10 30 50 50 10"})).unwrap();
        let id = NodeId(node["id"].as_u64().unwrap());
        session
            .edit("Name path", |doc, _| {
                let node = doc.node_mut(id).unwrap();
                node.name = Some(name.to_owned());
                if let Some(svg_id) = svg_id {
                    let mut extras = node.extras_mut();
                    extras.attrs.get_or_insert_with(Default::default).svg_id = Some(svg_id.to_owned());
                }
                Ok(())
            })
            .unwrap();
        id
    }

    fn marked_element(source: &str, id: NodeId) -> &str {
        let marker = format!("data-vc-source-node=\"{}\"", id.0);
        source.lines().find(|line| line.contains(&marker)).unwrap().trim()
    }

    #[test]
    fn svg_source_checks_working_layer_image_access() {
        use vectorcraft_doc::{ImageObject, LinkInfo, Node};
        let dir = vectorcraft_testkit::TempDir::new("source-image");
        let path = dir.join("linked.png");
        std::fs::write(&path, []).unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[dir.as_path()], &[]).unwrap();
        for symbol in [true, false] {
            let mut session = editing_session();
            let id = add_named_path(&mut session, "Artwork", None);
            if symbol {
                session.execute("symbol.new", &json!({"name":"Artwork","ids":[id.0]})).unwrap();
                session.execute("symbol.edit", &json!({"name":"Artwork"})).unwrap();
            } else {
                session.execute("transparency.makeOpacityMask", &json!({"ids":[id.0]})).unwrap();
            }
            // Put the linked image directly on the live work layer, before any sync to its definition.
            let st = session.doc_mut().unwrap();
            let doc = std::sync::Arc::make_mut(&mut st.doc);
            let layer = doc.symbol_edit.as_ref().map(|e| e.layer).or(doc.mask_edit.map(|e| e.layer)).unwrap();
            let image = doc.alloc_id();
            let node = Node::new(
                image,
                NodeKind::Image(Box::new(ImageObject {
                    key: "linked".into(),
                    width: 10,
                    height: 10,
                    xf: craft_geom::Affine::IDENTITY,
                    link: Some(LinkInfo { path: path.to_string_lossy().into_owned(), ..Default::default() }),
                    placement: Default::default(),
                    pixels: None,
                })),
            );
            doc.insert(Some(layer), 0, node).unwrap();
            let allowed = crate::file_access::confine(roots.as_ref(), || session.execute(QUERY, &json!({}))).unwrap();
            assert!(allowed["source"].as_str().unwrap().contains("linked.png"));
            let denied = crate::file_access::AutomationRoots::none();
            let query = crate::file_access::confine(Some(&denied), || session.execute(QUERY, &json!({})));
            assert!(query.is_err(), "working layer images require read access");
            let edit = crate::file_access::confine(Some(&denied), || session.execute(EDIT, &allowed));
            assert!(edit.is_err(), "a draft also requires read access to its projection");
        }
    }

    #[test]
    fn svg_source_records_committed_pixel_geometry() {
        let mut session = editing_session();
        session.paint.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        session.paint.stroke = vectorcraft_color::Paint::None;
        let made = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        session.execute("object.setPixelAligned", &json!({"id":id.0,"on":true})).unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let start = session.journal.len();
        let draft = source.replace("M10 10 L50 10", "M10 10.2 L60 10.2");
        assert_ne!(draft, source);
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        assert!(committed["source"].as_str().unwrap().contains("M10 10 L60 10"));
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);

        session.execute("edit.clear", &json!({"ids":[id.0]})).unwrap();
        session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0, "undo restored the original object");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], committed["source"]);
    }

    #[test]
    fn svg_source_sets_opacity_and_undoes_without_replacing_the_path() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Opacity Shape", None);
        let before = session.doc().unwrap().doc.node(id).unwrap().clone();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let marker = format!(r#"data-vc-source-node="{}""#, id.0);
        let source = original["source"].as_str().unwrap();
        assert_eq!(source.matches(&marker).count(), 1);
        let draft = source.replace(&marker, &format!(r#"{marker} opacity="0.375125""#));
        let applied =
            session.execute(EDIT, &json!({"uid":original["uid"],"revision":original["revision"],"identity":original["identity"],"source":draft}));
        assert!(applied.is_ok(), "SVG Source opacity edit: {applied:?}");
        assert_eq!(applied.unwrap()["changed"], 1);
        let mut expected = before.clone();
        expected.opacity = 0.375125;
        assert_eq!(session.doc().unwrap().doc.node(id).unwrap(), &expected);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().doc.node(id).unwrap(), &before);
    }

    /// An object with a raster effect shows its opacity on the group of its filter, at full opacity
    /// too, and takes the edit there.
    #[test]
    fn svg_source_edits_the_opacity_of_an_object_with_effects() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Shape", None);
        session.execute("effect.apply", &json!({"ids":[id.0],"effect":"blur.gaussian","item":null,"params":{"radius":3}})).unwrap();
        let before = session.doc().unwrap().doc.node(id).unwrap().clone();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let source = base["source"].as_str().unwrap();
        let marker = format!(r#"data-vc-source-opacity="{}""#, id.0);
        assert_eq!(source.matches(&marker).count(), 1, "{source}");
        assert!(!marked_element(source, id).contains("opacity="), "{source}");
        // The object's own element is inside the filter, where its opacity would not fade the blur.
        let node = format!(r#"data-vc-source-node="{}""#, id.0);
        let inside = source.replace(&node, &format!(r#"{node} opacity="0.375125""#));
        let request = json!({"uid":base["uid"],"revision":base["revision"],"identity":base["identity"],"source":inside});
        assert!(session.execute(EDIT, &request).is_err());
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), base);

        let start = session.journal.len();
        let draft = source.replace(&marker, &format!(r#"{marker} opacity="0.375125""#));
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        let mut expected = before.clone();
        expected.opacity = 0.375125;
        assert_eq!(session.doc().unwrap().doc.node(id).unwrap(), &expected);
        let current = session.execute(QUERY, &json!({})).unwrap();
        let shown = current["source"].as_str().unwrap();
        assert_eq!(shown.matches(r#" opacity="0.375""#).count(), 1, "{shown}");
        assert!(shown.lines().any(|line| line.contains(&marker) && line.contains(r#" opacity="0.375""#)), "{shown}");

        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().doc.node(id).unwrap(), &before);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        assert_eq!(session.doc().unwrap().doc.node(id).unwrap(), &expected);
        // Without the attribute the object is fully opaque again.
        let current = session.execute(QUERY, &json!({})).unwrap();
        let restored = current["source"].as_str().unwrap().replace(r#" opacity="0.375""#, "");
        assert_eq!(apply_source(&mut session, &current, restored)["changed"], 1);
        assert_eq!(session.doc().unwrap().doc.node(id).unwrap(), &before);
    }

    #[test]
    fn svg_source_group_opacity_is_atomic_and_keeps_child_opacity() {
        let mut session = editing_session();
        let first = add_named_path(&mut session, "First", None);
        let second = add_named_path(&mut session, "Second", None);
        session.execute("select.set", &json!({"ids":[first.0,second.0]})).unwrap();
        let group = NodeId(session.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        let base = session.execute(QUERY, &json!({})).unwrap();
        let marker = |id: NodeId| format!(r#"data-vc-source-node="{}""#, id.0);
        let source = base["source"].as_str().unwrap();
        let draft = source
            .replace(&marker(first), &format!(r#"{} opacity="25%""#, marker(first)))
            .replace(&marker(group), &format!(r#"{} opacity="0.5""#, marker(group)));
        let request = |source: String| json!({"uid":base["uid"],"revision":base["revision"],"identity":base["identity"],"source":source});
        let bad = draft.replace("25%", "invalid");
        let undo = session.doc().unwrap().history.undo.len();
        assert!(session.execute(EDIT, &request(bad)).is_err());
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), base);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo);
        assert_eq!(session.execute(EDIT, &request(draft)).unwrap()["changed"], 2);
        let opacity = |session: &Session, id| session.doc().unwrap().doc.node(id).unwrap().opacity;
        assert_eq!((opacity(&session, first), opacity(&session, second), opacity(&session, group)), (0.25, 1.0, 0.5));
        let current = session.execute(QUERY, &json!({})).unwrap();
        let restored = current["source"].as_str().unwrap().replace(" opacity=\"0.25\"", "");
        assert_eq!(apply_source(&mut session, &current, restored)["changed"], 1);
        assert_eq!((opacity(&session, first), opacity(&session, group)), (1.0, 0.5));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(opacity(&session, first), 0.25);
    }

    #[test]
    fn svg_source_records_precise_opacity_on_global_edit_peers() {
        let mut session = editing_session();
        let peer = add_named_path(&mut session, "Peer", None);
        let model = add_named_path(&mut session, "Model", None);
        session.execute("select.set", &json!({"ids":[model.0]})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let marker = format!(r#"data-vc-source-node="{}""#, model.0);
        let draft = base["source"].as_str().unwrap().replace(&marker, &format!(r#"{marker} opacity="0.375125""#));
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        let opacity = |session: &Session, id| session.doc().unwrap().doc.node(id).unwrap().opacity;
        assert_eq!((opacity(&session, model), opacity(&session, peer)), (0.375125, 0.375125));
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        assert_eq!(params["recorded"]["peer_opacities"][peer.0.to_string()].as_f64().unwrap() as f32, 0.375125);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        assert_eq!((opacity(&session, model), opacity(&session, peer)), (0.375125, 0.375125));
    }

    #[test]
    fn svg_source_replays_a_new_opacity_with_the_same_projected_spelling() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Opacity", None);
        session
            .edit("Set opacity", |doc, _| {
                doc.node_mut(id).unwrap().opacity = 0.375125;
                Ok(())
            })
            .unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("opacity=\"0.375\"", "opacity=\"0.3752\"");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], base["source"]);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().doc.node(id).unwrap().opacity, 0.375125);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        assert_eq!(session.doc().unwrap().doc.node(id).unwrap().opacity, 0.3752);
    }

    #[test]
    fn svg_source_geometry_replacement_clears_the_key_anchor() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Shape", None);
        let key = Some((id, (0, 1)));
        session
            .select(|_, selection| {
                selection.objects = vec![id];
                selection.key_anchor = key;
            })
            .unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert_eq!(apply_source(&mut session, &original, source.replace("C20 10 30 50 50 10", "L70 10"))["changed"], 1);
        assert_eq!(session.doc().unwrap().selection.key_anchor, None);
        assert_eq!(session.doc().unwrap().selection.objects, vec![id]);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().selection.key_anchor, key);
    }

    #[test]
    fn svg_source_disallows_geometry_edits_with_object_effects() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Shape", None);
        session.execute("effect.apply", &json!({"ids":[id.0],"effect":"blur.gaussian","item":null,"params":{"radius":3}})).unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let old = "C20 10 30 50 50 10";
        assert!(source.contains(old));
        let draft = source.replace(old, "C20 10 30 70 50 10");
        let error = session
            .execute(EDIT, &json!({"uid":original["uid"],"revision":original["revision"],"identity": original["identity"], "source":draft}))
            .unwrap_err();
        assert!(error.to_string().contains("ordinary paths"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), original);
    }

    #[test]
    fn svg_source_requires_document_identity_at_the_current_revision() {
        let mut session = editing_session();
        session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let draft = original["source"].as_str().unwrap().replace("L50 10", "L60 10");
        let mut request = json!({"uid":original["uid"],"revision":original["revision"],"source":draft});
        for identity in [None, Some(json!(42)), Some(json!("another drawing"))] {
            if let Some(identity) = identity {
                request["identity"] = identity;
            }
            assert!(session.execute(EDIT, &request).unwrap_err().to_string().contains("Refresh SVG Source"));
            assert_eq!(session.execute(QUERY, &json!({})).unwrap(), original);
        }
        request["identity"] = original["identity"].clone();
        // `baseSource` is not needed at the current revision, but it must be text when it is given.
        for base in [json!(1), json!(["M10 10"])] {
            request["baseSource"] = base;
            assert!(session.execute(EDIT, &request).unwrap_err().to_string().contains("`baseSource` must be text"));
            assert_eq!(session.execute(QUERY, &json!({})).unwrap(), original);
        }
        request["baseSource"] = Value::Null;
        assert_eq!(session.execute(EDIT, &request).unwrap()["changed"], 1);
    }

    #[test]
    fn svg_source_draft_survives_selection_but_rejects_a_changed_projection() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Shape", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let base = original["source"].as_str().unwrap();
        let request = json!({
            "uid": original["uid"], "revision": original["revision"], "identity": original["identity"], "baseSource": base,
            "source": base.replace("id=\"Shape\"", "id=\"Edited\""),
        });
        session.execute("select.none", &json!({})).unwrap();
        assert_ne!(session.doc().unwrap().revision, original["revision"].as_u64().unwrap());
        let mut unverified = request.clone();
        unverified.as_object_mut().unwrap().remove("identity");
        assert!(session.execute(EDIT, &unverified).unwrap_err().to_string().contains("Refresh SVG Source"));
        assert_eq!(session.execute(EDIT, &request).unwrap()["changed"], 1);
        let changed = session.execute(QUERY, &json!({})).unwrap();
        assert!(marked_element(changed["source"].as_str().unwrap(), id).contains("id=\"Edited\""));
        assert!(session.execute(EDIT, &request).unwrap_err().to_string().contains("Refresh SVG Source"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), changed);
    }

    #[test]
    fn svg_source_draft_rejects_an_identical_replacement_after_undo() {
        let mut session = editing_session();
        let path = json!({"d":"M10 10 L50 10"});
        let created = session.execute("path.create", &path).unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let base = original["source"].as_str().unwrap();
        let draft = base.replace("L50 10", "L70 10");
        assert_ne!(draft, base);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("path.create", &path).unwrap()["id"], created["id"]);
        let replacement = session.execute(QUERY, &json!({})).unwrap();
        assert_eq!(replacement["source"], original["source"]);
        let error = session
            .execute(
                EDIT,
                &json!({
                    "uid": original["uid"], "revision": original["revision"], "identity": original["identity"],
                    "baseSource": base, "source": draft,
                }),
            )
            .unwrap_err();
        assert!(error.to_string().contains("Refresh SVG Source"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), replacement);
    }

    #[test]
    fn svg_source_draft_rejects_identical_art_after_revert() {
        let mut session = editing_session();
        add_named_path(&mut session, "Shape", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let base = original["source"].as_str().unwrap();
        let document = (*session.doc().unwrap().doc).clone();
        assert!(session.replace_document(0, document));
        let replacement = session.execute(QUERY, &json!({})).unwrap();
        assert_eq!(replacement["source"], original["source"]);
        let request = json!({
            "uid": original["uid"], "revision": original["revision"], "identity": original["identity"],
            "baseSource": base, "source": base.replace("id=\"Shape\"", "id=\"Edited\""),
        });
        assert!(session.execute(EDIT, &request).unwrap_err().to_string().contains("Refresh SVG Source"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), replacement);
    }

    #[test]
    fn svg_source_action_replays_when_redo_restores_its_object() {
        let mut session = editing_session();
        let made = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let draft = source.replace("M10 10 L50 10", "M10 10 L70 10");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        assert!(session.execute(command, params).is_err(), "the object has not been restored yet");
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        let after = session.execute(QUERY, &json!({})).unwrap();
        assert!(marked_element(after["source"].as_str().unwrap(), id).contains("M10 10 L70 10"));
    }

    #[test]
    fn svg_source_action_preserves_a_reserved_node_id_through_history() {
        let mut fixture = editing_session();
        let path = add_named_path(&mut fixture, "Shape", None);
        let mut doc = (*fixture.doc().unwrap().doc).clone();
        let id = NodeId(u64::MAX);
        doc.node_mut(path).unwrap().id = id;
        doc.fix_next_id();
        assert!(id.0 > doc.peek_next_id());
        let mut session = Session::new();
        session.add_document(doc, None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert!(marked_element(source, id).contains("id=\"Shape\""));
        let start = session.journal.len();
        let draft = source.replace("id=\"Shape\"", "id=\"Edited\"");
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };

        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0);
        session.execute("edit.undo", &json!({})).unwrap();
        session.begin_undo_group();
        session.execute("path.create", &json!({"d":"M10 20 L50 20"})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        session.end_undo_group(true);
        assert!(marked_element(session.execute(QUERY, &json!({})).unwrap()["source"].as_str().unwrap(), id).contains("id=\"Shape\""));
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
    }

    #[test]
    fn editing_an_ordinary_projected_path_is_one_undo_step() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 120, "height": 100})).unwrap();
        let old_curve = "C20 10 30 50 50 10";
        let new_curve = "C20 10 30 70 50 10";
        session.execute("path.create", &json!({"d": format!("M10 10 {old_curve}")})).unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert!(source.contains(old_curve));
        let request = json!({
            "uid": original["uid"],
            "revision": original["revision"],
            "identity": original["identity"],
            "source": source.replace(old_curve, new_curve),
        });
        assert_eq!(session.execute(EDIT, &request).unwrap()["changed"], 1);
        assert!(session.execute(QUERY, &json!({})).unwrap()["source"].as_str().unwrap().contains(new_curve));
        assert!(session.execute(EDIT, &request).is_err(), "the previous revision is stale");
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], original["source"]);
    }

    #[test]
    fn recorded_svg_source_edits_replay_after_undo_and_an_unrelated_edit() {
        let mut session = editing_session();
        let edited = add_named_path(&mut session, "Original", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let draft = source.replace("id=\"Original\"", "id=\"Updated\" class=\"replayed\"").replace("C20 10 30 50 50 10", "C 20,10 30,70 50,10");
        let recording = session.journal.len();
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(recording);
        assert_eq!(action.len(), 1, "a single source edit records one action step");

        session.execute("edit.undo", &json!({})).unwrap();
        let unrelated = add_named_path(&mut session, "Unrelated", None);
        let before = session.execute(QUERY, &json!({})).unwrap();
        assert_ne!(before["revision"], original["revision"]);
        let (command, params) = &action[0];
        session.execute(command, params).expect("the recorded SVG action should replay after the revision changes");
        let current = session.execute(QUERY, &json!({})).unwrap();
        let replay = current["source"].as_str().unwrap();
        let element = marked_element(replay, edited);
        assert!(element.contains("id=\"Updated\"") && element.contains("class=\"replayed\"") && element.contains("C20 10 30 70 50 10"), "{element}");
        assert!(marked_element(replay, unrelated).contains("id=\"Unrelated\""));
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0, "repeating the applied edits does nothing");
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], before["source"]);

        session.execute("file.new", &json!({"width": 120, "height": 100})).unwrap();
        add_named_path(&mut session, "Original", None);
        let other = session.execute(QUERY, &json!({})).unwrap();
        let error = session.execute(command, params).unwrap_err().to_string();
        assert!(error.contains("original open drawing"), "{error}");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), other);

        session.execute("document.activate", &json!({"index": 0})).unwrap();
        session.execute("edit.clear", &json!({"ids": [edited.0]})).unwrap();
        let missing = session.execute(QUERY, &json!({})).unwrap();
        let error = session.execute(command, params).unwrap_err().to_string();
        assert!(error.contains("object is missing"), "{error}");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), missing);
    }

    #[test]
    fn svg_source_identity_is_required_only_for_drafts() {
        let mut session = editing_session();
        add_named_path(&mut session, "Logo", None);
        let commands = session.commands();
        let edit = commands.iter().find(|command| command.id == EDIT).unwrap();
        assert!(edit.params.contains("Only drafts require identity."));

        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("id=\"Logo\"", "id=\"New\"");
        let start = session.journal.len();
        apply_source(&mut session, &base, draft);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        let current = session.execute(QUERY, &json!({})).unwrap();
        let mut mixed = params.clone();
        mixed["identity"] = current["identity"].clone();
        let error = session.execute(command, &mixed).unwrap_err().to_string();
        assert!(error.contains("either the current SVG Source draft or a recorded edit"), "{error}");
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
    }

    #[test]
    fn simplifying_a_projected_path_keeps_its_geometry_editable() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Editable", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let path = original["source"].as_str().unwrap();
        let straight = path.replace("C20 10 30 50 50 10", "L50 10");
        assert_eq!(apply_source(&mut session, &original, straight)["changed"], 1);
        assert!(vectorcraft_svg::export(&session.doc().unwrap().doc, &ExportOptions::default()).contains("<line "));

        let current = session.execute(QUERY, &json!({})).unwrap();
        let source = current["source"].as_str().unwrap();
        let element = marked_element(source, id);
        assert!(element.starts_with("<path ") && element.contains("d=\"M10 10 L50 10\""), "a straight native path remains editable: {element}");
        let edited = source.replace("M10 10 L50 10", "M10 10 L60 20");
        assert_eq!(apply_source(&mut session, &current, edited)["changed"], 1);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], current["source"]);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], original["source"]);
    }

    #[test]
    fn a_path_with_multiple_fills_has_one_editable_geometry() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{AppearanceItem, FillLayer};

        let mut session = editing_session();
        let id = add_named_path(&mut session, "Layered", None);
        session
            .edit("Stack fills", |doc, _| {
                let mut top = FillLayer::new(Paint::solid(Color::rgb8(20, 30, 200)));
                top.opacity = 0.5;
                doc.node_mut(id).unwrap().appearance.items =
                    vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(200, 20, 30)))), AppearanceItem::Fill(top)];
                Ok(())
            })
            .unwrap();
        let appearance = session.doc().unwrap().doc.node(id).unwrap().appearance.clone();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let old_curve = "C20 10 30 50 50 10";
        let new_curve = "C20 10 30 70 50 10";
        assert_eq!(source.matches(old_curve).count(), 2);
        let editable = source.lines().find(|line| line.contains("data-vc-source-path=")).expect("one path projects the native edit");
        assert_eq!(source.matches("data-vc-source-path=").count(), 1);
        let copy = source.lines().find(|line| line.contains(old_curve) && *line != editable).unwrap();
        let copy_only = source.replacen(copy, &copy.replace(old_curve, new_curve), 1);
        assert!(
            session
                .execute(EDIT, &json!({"uid":original["uid"],"revision":original["revision"],"identity": original["identity"], "source":copy_only}))
                .is_err()
        );

        let edited = source.replacen(editable, &editable.replace(old_curve, new_curve), 1).replacen("id=\"Layered\"", "id=\"Renamed\"", 1);
        assert_eq!(apply_source(&mut session, &original, edited)["changed"], 1);
        let current = session.execute(QUERY, &json!({})).unwrap();
        let source = current["source"].as_str().unwrap();
        assert!(marked_element(source, id).contains("id=\"Renamed\""));
        assert_eq!(source.matches(new_curve).count(), 2);
        assert_eq!(session.doc().unwrap().doc.node(id).unwrap().appearance, appearance);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], original["source"]);
    }

    #[test]
    fn a_grouped_single_fill_or_stroke_has_one_editable_geometry() {
        use vectorcraft_color::{BlendMode, Color, Paint};
        use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};

        // A translucent object too keeps the blend mode on its fill here, and not on the group.
        for (stroke_only, opacity) in [(false, 1.0), (true, 1.0), (false, 0.5)] {
            let mut session = editing_session();
            let id = add_named_path(&mut session, "Grouped", None);
            session
                .edit("Set blended appearance", |doc, _| {
                    let paint = Paint::solid(Color::rgb8(200, 20, 30));
                    let item = if stroke_only {
                        let mut stroke = StrokeLayer::new(paint, 2.0);
                        stroke.blend = BlendMode::Multiply;
                        AppearanceItem::Stroke(stroke)
                    } else {
                        let mut fill = FillLayer::new(paint);
                        fill.blend = BlendMode::Multiply;
                        AppearanceItem::Fill(fill)
                    };
                    let node = doc.node_mut(id).unwrap();
                    node.appearance.items = vec![item];
                    node.opacity = opacity;
                    Ok(())
                })
                .unwrap();
            let original = session.execute(QUERY, &json!({})).unwrap();
            let source = original["source"].as_str().unwrap();
            let element = marked_element(source, id);
            assert!(element.starts_with("<g ") && !element.contains("mix-blend-mode"), "opacity {opacity}: {element}");
            assert_eq!(source.matches("data-vc-source-path=").count(), 1, "stroke only: {stroke_only}, opacity {opacity}");
            let draft = source.replace("C20 10 30 50 50 10", "C20 10 30 70 50 10");
            assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
            let current = session.execute(QUERY, &json!({})).unwrap();
            assert!(current["source"].as_str().unwrap().contains("C20 10 30 70 50 10"));
            session.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], original["source"]);
        }
    }

    #[test]
    fn first_svg_id_edit_cannot_steal_the_id_of_a_hidden_object() {
        let mut session = editing_session();
        let visible = add_named_path(&mut session, "Visible", None);
        let hidden = add_named_path(&mut session, "Hidden", None);
        session
            .edit("Hide path", |doc, _| {
                doc.node_mut(hidden).unwrap().visible = false;
                Ok(())
            })
            .unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert!(marked_element(source, visible).contains("id=\"Visible\""));
        assert!(!source.contains("id=\"Hidden\""));
        let draft = source.replace("id=\"Visible\"", "id=\"Hidden\"");
        let request = json!({"uid": original["uid"], "revision": original["revision"], "identity": original["identity"], "source": draft});
        let result = session.execute(EDIT, &request);
        assert!(result.is_err_and(|error| error.to_string().contains("outside SVG Source")));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), original);
    }

    #[test]
    fn recorded_svg_edit_does_not_follow_a_reused_node_id() {
        let mut session = editing_session();
        let path = json!({"d": "M10 10 C20 10 30 50 50 10"});
        let made = session.execute("path.create", &path).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let element = marked_element(source, id);
        let draft = source.replace(element, &element.replacen("<path ", "<path class=\"edited\" ", 1));
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected exactly one recorded SVG Source edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1, "redo restored the original object");
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        let replacement = session.execute("path.create", &path).unwrap();
        assert_eq!(replacement["id"], made["id"], "the replacement deliberately reuses the same numeric ID");
        let before = session.execute(QUERY, &json!({})).unwrap();
        let result = session.execute(command, params);
        assert!(result.is_err_and(|error| error.to_string().contains("A recorded SVG Source object is missing")));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), before);
    }

    #[test]
    fn svg_source_actions_after_cancel_target_only_surviving_objects() {
        let mut session = editing_session();
        session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let start = session.journal.len();
        let draft = base["source"].as_str().unwrap().replace("L50 10", "L60 10");
        apply_source(&mut session, &base, draft);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();

        session.begin_interaction("Preview").unwrap();
        let preview = json!({"d":"M10 30 L50 30"});
        let made = session.preview("path.create", &preview).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("L50 30", "L60 30");
        apply_source(&mut session, &base, draft);
        let interaction = session.doc().unwrap().interaction.as_ref().unwrap();
        let (_, preview_params) = interaction.preview_commands.last().unwrap();
        let discarded = json!({"recorded":preview_params["recorded"]});
        assert!(!discarded["recorded"].is_null());

        session.cancel_interaction().unwrap();
        let replacement = session.execute("path.create", &preview).unwrap();
        assert_eq!(replacement["id"], made["id"]);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        let before = session.execute(QUERY, &json!({})).unwrap();
        assert!(session.execute(EDIT, &discarded).unwrap_err().to_string().contains("recorded SVG Source object is missing"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), before);
    }

    #[test]
    fn svg_source_held_preview_reapplies_after_deselect_and_records_the_edit() {
        let mut session = editing_session();
        let outdated = session.execute(QUERY, &json!({})).unwrap();
        let made = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        session.execute("select.set", &json!({"ids":[made["id"]]})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("L50 10", "L60 10");
        let request = json!({
            "uid":base["uid"],"revision":base["revision"],"identity":base["identity"],"source":draft,"baseSource":outdated["source"],
        });
        let start = session.journal.len();
        session.begin_interaction("Edit SVG Source").unwrap();
        let it = session.doc_mut().unwrap().interaction.as_mut().unwrap();
        it.dialog = true;
        it.field_preview = true;
        assert_eq!(session.preview(EDIT, &request).unwrap()["changed"], 1);
        let deselected = session.execute("select.none", &json!({})).unwrap();
        assert!(deselected["warning"].is_null(), "{deselected}");
        assert!(session.doc().unwrap().selection.is_empty());
        assert!(session.execute(QUERY, &json!({})).unwrap()["source"].as_str().unwrap().contains("L60 10"));
        session.commit_interaction().unwrap();

        let action = session.journal_for_action(start);
        let [(selection_command, _), (command, params)] = action.as_slice() else { panic!("expected deselection and one edit: {action:?}") };
        assert_eq!(selection_command, "select.none");
        assert_eq!(command, EDIT);
        assert!(params["recorded"]["patches"].as_array().is_some_and(|patches| patches.len() == 1));
        let committed = session.execute(QUERY, &json!({})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], base["source"]);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], committed["source"]);

        let mut mixed = request;
        mixed["recorded"] = params["recorded"].clone();
        let error = session.execute(EDIT, &mixed).unwrap_err();
        assert!(error.to_string().contains("Use either the current SVG Source draft or a recorded edit"));
    }

    #[test]
    fn a_recorded_edit_of_another_process_is_refused() {
        let mut session = editing_session();
        session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let start = session.journal.len();
        apply_source(&mut session, &base, base["source"].as_str().unwrap().replace("L50 10", "L60 10"));
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        for scope in [json!("0123456789abcdef"), Value::Null] {
            let mut other = params.clone();
            other["recorded"]["scope"] = scope;
            let error = session.execute(command, &other).unwrap_err();
            assert_eq!(error.to_string(), bad(EDIT, OTHER_DRAWING).to_string());
        }
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], base["source"]);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
    }

    #[test]
    fn commands_that_need_an_identity_fail_without_random_numbers() {
        let mut session = editing_session();
        let path = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let source = base["source"].as_str().unwrap().replace("L50 10", "L60 10");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, source.clone())["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, recorded)] = action.as_slice() else { panic!("Expected one recorded edit.") };
        assert_eq!(command, EDIT);
        session.execute("edit.undo", &json!({})).unwrap();

        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "source": source});
        let patch = json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "remove": [path["id"]]});
        let revision = session.doc().unwrap().revision;

        let _no_tag = super::super::clipboard::WithoutProcessTag::new();
        for (id, params) in [(QUERY, json!({})), (EDIT, draft), (EDIT, recorded.clone()), ("document.patch", patch)] {
            let error = session.execute(id, &params).unwrap_err();
            assert!(matches!(&error, crate::EngineError::Disabled(cmd, why) if cmd == id && why == NO_SCOPE), "{error}");
            assert_eq!(session.doc().unwrap().revision, revision);
        }
        let inspected = session.execute("document.inspect", &json!({})).unwrap();
        assert_eq!(inspected.get("identity"), Some(&Value::Null));
        assert_eq!(inspected["revision"], revision);
    }

    #[test]
    fn svg_source_preview_stamp_survives_being_set_aside_but_not_replacement() {
        let path = json!({"d":"M10 30 L50 30"});
        for deferred in [false, true] {
            let mut session = editing_session();
            session.begin_interaction("Preview").unwrap();
            let made = session.preview("path.create", &path).unwrap();
            let id = NodeId(made["id"].as_u64().unwrap());
            let base = session.execute(QUERY, &json!({})).unwrap();
            let draft = base["source"].as_str().unwrap().replace("L50 30", "L60 30");
            apply_source(&mut session, &base, draft);
            let st = session.doc_mut().unwrap();
            let stamp = st.svg_source_targets[&id];
            st.interaction.as_mut().unwrap().dialog = true;
            session
                .outside_interaction("select.none", &json!({}), |session| {
                    let st = session.doc().unwrap();
                    assert!(st.doc.node(id).is_none());
                    assert!(!st.svg_source_targets.contains_key(&id));
                    Ok(json!({}))
                })
                .unwrap();
            let st = session.doc_mut().unwrap();
            assert!(st.doc.node(id).is_some());
            assert_eq!(st.svg_source_targets[&id], stamp);
            st.interaction.as_mut().unwrap().dialog = false;
            if deferred {
                session.prefs.real_time_drawing = false;
                session
                    .apply_actions(vec![vectorcraft_tools::Action::Preview("path.create".into(), path.clone()), vectorcraft_tools::Action::Commit])
                    .unwrap();
            } else {
                session.preview("path.create", &path).unwrap();
            }
            let st = session.doc().unwrap();
            assert!(st.doc.node(id).is_some(), "the replacement uses the same ID");
            assert!(!st.svg_source_targets.contains_key(&id));
        }
    }

    #[test]
    fn svg_source_releases_stamps_for_discarded_text_and_symbol_work_layers() {
        let mut session = editing_session();
        let text = session.execute("text.create", &json!({"x":10,"y":40,"text":""})).unwrap();
        let text = NodeId(text["id"].as_u64().unwrap());
        session.doc_mut().unwrap().svg_source_targets.insert(text, 1);
        session.execute("text.discardEmpty", &json!({"id":text.0})).unwrap();
        assert!(!session.doc().unwrap().svg_source_targets.contains_key(&text));

        add_named_path(&mut session, "Shape", None);
        session.execute("symbol.new", &json!({"name":"Shape"})).unwrap();
        session.execute("symbol.edit", &json!({"name":"Shape"})).unwrap();
        let st = session.doc_mut().unwrap();
        let layer = st.doc.symbol_edit.as_ref().unwrap().layer;
        st.svg_source_targets.insert(layer, 1);
        session.execute("symbol.exitEditing", &json!({})).unwrap();
        assert!(!session.doc().unwrap().svg_source_targets.contains_key(&layer));
    }

    #[test]
    fn svg_source_discards_redo_that_could_restore_discarded_empty_text() {
        let mut session = editing_session();
        let text = session.execute("text.create", &json!({"x":10,"y":40,"text":""})).unwrap();
        let text = NodeId(text["id"].as_u64().unwrap());
        session.doc_mut().unwrap().svg_source_targets.insert(text, 1);
        session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().history.redo.len(), 1);

        assert_eq!(session.execute("text.discardEmpty", &json!({"id":text.0})).unwrap()["removed"], true);
        assert!(session.doc().unwrap().history.redo.is_empty());
        let _ = session.execute("edit.redo", &json!({}));
        let st = session.doc().unwrap();
        assert!(st.doc.node(text).is_none());
        assert!(!st.svg_source_targets.contains_key(&text));
    }

    #[test]
    fn svg_source_recording_survives_a_guarded_undo_that_panics() {
        let mut session = editing_session();
        let made = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("L50 10", "L60 10");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();

        let result = session.run_guarded("test", |session| {
            session.execute("edit.undo", &json!({}))?;
            assert!(session.doc()?.doc.node(id).is_none());
            panic!("after undo")
        });
        assert!(matches!(result, Err(crate::EngineError::Internal { msg, .. }) if msg.contains("after undo")));
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        assert!(session.execute(QUERY, &json!({})).unwrap()["source"].as_str().unwrap().contains("L60 10"));
    }

    #[test]
    fn svg_source_rejects_competing_global_edit_geometry_in_a_draft_and_action() {
        let mut session = editing_session();
        session.execute("path.create", &json!({"d":"M10 30 L50 30"})).unwrap();
        session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("L50 10", "L60 10").replace("L50 30", "L70 30");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft.clone())["changed"], 2);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);

        let base = session.execute(QUERY, &json!({})).unwrap();
        let request = json!({"uid":base["uid"],"revision":base["revision"],"identity":base["identity"],"source":draft});
        let history = session.doc().unwrap().history.undo.len();
        for (cmd, input) in [(EDIT, &request), (command.as_str(), params)] {
            assert!(session.execute(cmd, input).unwrap_err().to_string().contains("Global Edit would overwrite an explicit SVG Source path edit"));
            assert_eq!(session.execute(QUERY, &json!({})).unwrap(), base);
            assert_eq!(session.doc().unwrap().history.undo.len(), history);
        }

        let single = base["source"].as_str().unwrap().replace("L50 10", "L60 10");
        assert_eq!(apply_source(&mut session, &base, single)["changed"], 1);
        let after = session.execute(QUERY, &json!({})).unwrap();
        let after = after["source"].as_str().unwrap();
        assert!(after.contains("L60 10") && after.contains("L60 30"));

        session.execute("edit.undo", &json!({})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let agreeing = base["source"].as_str().unwrap().replace("L50 10", "L60 10").replace("L50 30", "L60 30");
        assert_eq!(apply_source(&mut session, &base, agreeing)["changed"], 2);
    }

    #[test]
    fn svg_source_rejects_global_edit_that_reroutes_an_explicit_connector() {
        let mut session = editing_session();
        let model = session.execute("path.create", &json!({"d":"M0 0 L20 0 L20 20 L0 20 Z"})).unwrap();
        let peer = session.execute("path.create", &json!({"d":"M40 50 L60 50 L60 70 L40 70 Z"})).unwrap();
        session.execute("connector.create", &json!({"start":{"object":peer["id"],"port":"right"},"end":[100,60],"route":"straight"})).unwrap();
        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let source = base["source"].as_str().unwrap();
        let draft = source.replace("M0 0 L20 0 L20 20 L0 20 Z", "M0 10 L20 10 L20 30 L0 30 Z").replace("M60 60 L100 60", "M60 60 L110 60");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft.clone())["changed"], 2);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);

        let base = session.execute(QUERY, &json!({})).unwrap();
        let request = json!({"uid":base["uid"],"revision":base["revision"],"identity":base["identity"],"source":draft});
        let history = session.doc().unwrap().history.undo.len();
        for (cmd, input) in [(EDIT, &request), (command.as_str(), params)] {
            let error = session.execute(cmd, input).unwrap_err();
            assert!(error.to_string().contains("Global Edit would overwrite an explicit SVG Source path edit"), "{error}");
            assert_eq!(session.execute(QUERY, &json!({})).unwrap(), base);
            assert_eq!(session.doc().unwrap().history.undo.len(), history);
        }

        let draft = base["source"].as_str().unwrap().replace("M60 60 L100 60", "M65 60 L110 60");
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        let after = session.execute(QUERY, &json!({})).unwrap();
        assert!(after["source"].as_str().unwrap().contains("M60 60 L110 60"));
    }

    #[test]
    fn recorded_svg_edit_protects_an_already_applied_peer_path() {
        let mut session = editing_session();
        session.execute("path.create", &json!({"d":"M10 30 L50 30"})).unwrap();
        let model = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let move_peer = |source: &str| source.replace("M10 30 L50 30", "M10 31 L50 31");
        let draft = move_peer(base["source"].as_str().unwrap()).replace("L50 10", "L60 10");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 2);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();

        let base = session.execute(QUERY, &json!({})).unwrap();
        let partial = move_peer(base["source"].as_str().unwrap());
        assert_eq!(apply_source(&mut session, &base, partial)["changed"], 1);
        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let history = session.doc().unwrap().history.undo.len();
        let err = session.execute(command, params).unwrap_err();
        assert!(err.to_string().contains("Global Edit would overwrite an explicit SVG Source path edit"), "{err}");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), base);
        assert_eq!(session.doc().unwrap().history.undo.len(), history);
    }

    /// Starts Global Edit on `model`, stopping it first if it is still on.
    fn restart_global_edit(session: &mut Session, model: &Value) -> Value {
        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        let started = session.execute("select.globalEdit", &json!({})).unwrap();
        if started["active"] == true {
            return started["count"].clone();
        }
        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        session.execute("select.globalEdit", &json!({})).unwrap()["count"].clone()
    }

    #[test]
    fn recorded_svg_edit_rejects_a_global_edit_peer_the_recording_left_unchanged() {
        let mut session = editing_session();
        session.execute("path.create", &json!({"d":"M10 30 L50 30"})).unwrap();
        let model = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("M10 10 L50 10", "M10 10 L60 10");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        assert!(session.execute(QUERY, &json!({})).unwrap()["source"].as_str().unwrap().contains("M10 30 L60 30"));
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();

        // A third matching path joins Global Edit after the recording.
        let extra = session.execute("path.create", &json!({"d":"M10 50 L50 50"})).unwrap();
        assert_eq!(restart_global_edit(&mut session, &model), 3);
        let before = session.execute(QUERY, &json!({})).unwrap();
        let history = &session.doc().unwrap().history;
        let (undo, redo) = (history.undo.len(), history.redo.len());
        let err = session.execute(command, params).unwrap_err();
        assert!(err.to_string().contains("Replaying SVG Source would produce a different path from the recording"), "{err}");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), before);
        let history = &session.doc().unwrap().history;
        assert_eq!((history.undo.len(), history.redo.len()), (undo, redo));

        // Without the extra path, the same peers change and the replay applies.
        session.execute("edit.clear", &json!({"ids":[extra["id"]]})).unwrap();
        assert_eq!(restart_global_edit(&mut session, &model), 2);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        let source = session.execute(QUERY, &json!({})).unwrap();
        let source = source["source"].as_str().unwrap();
        assert!(source.contains("M10 10 L60 10") && source.contains("M10 30 L60 30"), "{source}");
    }

    #[test]
    fn recorded_svg_edit_rejects_a_connector_that_global_edit_reroutes_after_the_recording() {
        let mut session = editing_session();
        let peer = session.execute("path.create", &json!({"d":"M10 30 L30 30 L30 50 L10 50 Z"})).unwrap();
        let model = session.execute("path.create", &json!({"d":"M10 0 L30 0 L30 20 L10 20 Z"})).unwrap();
        assert_eq!(restart_global_edit(&mut session, &model), 2);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("M10 0 L30 0 L30 20 L10 20 Z", "M10 0 L40 0 L40 20 L10 20 Z");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        assert!(committed["source"].as_str().unwrap().contains("M10 30 L40 30 L40 50 L10 50 Z"));
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(restart_global_edit(&mut session, &model), 2);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], committed["source"]);
        session.execute("edit.undo", &json!({})).unwrap();

        // A connector bound to the matching object follows it when Global Edit resizes it.
        session.execute("connector.create", &json!({"start":{"object":peer["id"],"port":"right"},"end":[100,40],"route":"straight"})).unwrap();
        assert_eq!(restart_global_edit(&mut session, &model), 2);
        let before = session.execute(QUERY, &json!({})).unwrap();
        let history = &session.doc().unwrap().history;
        let (undo, redo) = (history.undo.len(), history.redo.len());
        let err = session.execute(command, params).unwrap_err();
        assert!(err.to_string().contains("Replaying SVG Source would produce a different path from the recording"), "{err}");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), before);
        let history = &session.doc().unwrap().history;
        assert_eq!((history.undo.len(), history.redo.len()), (undo, redo));
    }

    #[test]
    fn recorded_svg_edit_rejects_a_replay_after_a_matching_group_loses_a_path() {
        rejects_a_replay_after_a_matching_group_loses_a_path(false);
    }

    #[test]
    fn recorded_svg_edit_rejects_a_replay_after_a_matching_group_loses_its_first_path() {
        rejects_a_replay_after_a_matching_group_loses_a_path(true);
    }

    /// `line_first` draws each group's line before its frame, which puts the line on the other side
    /// of the frame in the group's children.
    fn rejects_a_replay_after_a_matching_group_loses_a_path(line_first: bool) {
        let mut session = editing_session();
        // Each group holds a frame and a line inside it, so removing the line keeps the group's bounds.
        let mut add_group = |y: i32| {
            let (bottom, middle) = (y + 20, y + 10);
            let line_d = format!("M20 {middle} L30 {middle}");
            let earlier = if line_first { Some(session.execute("path.create", &json!({"d":line_d})).unwrap()) } else { None };
            let frame = session.execute("path.create", &json!({"d":format!("M10 {y} L50 {y} L50 {bottom} L10 {bottom} Z")})).unwrap();
            let line = match earlier {
                Some(line) => line,
                None => session.execute("path.create", &json!({"d":line_d})).unwrap(),
            };
            session.execute("select.set", &json!({"ids":[frame["id"], line["id"]]})).unwrap();
            (session.execute("object.group", &json!({})).unwrap(), line)
        };
        add_group(50);
        let (model, line) = add_group(10);
        assert_eq!(restart_global_edit(&mut session, &model), 2);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("M10 10 L50 10 L50 30 L10 30 Z", "M10 10 L60 10 L60 30 L10 30 Z");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        let committed = committed["source"].as_str().unwrap();
        assert!(committed.contains("M10 50 L60 50 L60 70 L10 70 Z") && committed.contains("M20 60 L30 60"), "{committed}");
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();

        // The model group loses its line while Global Edit stays on and nothing is selected, so the
        // matching group keeps its line. With the model group selected again, Global Edit replaces
        // the matching group's contents with the model's on replay, which would delete that line.
        session.execute("select.none", &json!({})).unwrap();
        session.execute("edit.clear", &json!({"ids":[line["id"]]})).unwrap();
        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        assert!(session.doc().unwrap().global_edit.is_some());
        let before = session.execute(QUERY, &json!({})).unwrap();
        assert!(before["source"].as_str().unwrap().contains("M20 60 L30 60") && !before["source"].as_str().unwrap().contains("M20 20 L30 20"));
        let history = &session.doc().unwrap().history;
        let (undo, redo) = (history.undo.len(), history.redo.len());
        let err = session.execute(command, params).unwrap_err();
        assert!(err.to_string().contains("Replaying SVG Source would produce a different path from the recording"), "{err}");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), before);
        let history = &session.doc().unwrap().history;
        assert_eq!((history.undo.len(), history.redo.len()), (undo, redo));

        // A recording in which Global Edit removes the line replays with the same removal.
        let draft = before["source"].as_str().unwrap().replace("M10 10 L50 10 L50 30 L10 30 Z", "M10 10 L60 10 L60 30 L10 30 Z");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &before, draft)["changed"], 1);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        let source = committed["source"].as_str().unwrap();
        assert!(source.contains("M10 50 L60 50 L60 70 L10 70 Z") && !source.contains("M20 60 L30 60"), "{source}");
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], before["source"]);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], committed["source"]);
    }

    /// Records and replays an edit in which Global Edit removes `removed` paths from a matching group.
    /// Returns how many times lookups by ID walked the drawing while recording and while replaying.
    fn tree_walks_for_removed_peer_paths(removed: usize) -> (u64, u64) {
        let mut session = editing_session();
        let mut add_group = |y: i32| {
            let frame = session.execute("path.create", &json!({"d":format!("M10 {y} L50 {y} L50 {} L10 {} Z", y + 20, y + 20)})).unwrap();
            let middle = y + 10;
            let lines: Vec<_> = (0..removed)
                .map(|_| session.execute("path.create", &json!({"d":format!("M20 {middle} L30 {middle}")})).unwrap()["id"].clone())
                .collect();
            let ids: Vec<_> = std::iter::once(frame["id"].clone()).chain(lines.iter().cloned()).collect();
            session.execute("select.set", &json!({"ids":ids})).unwrap();
            (session.execute("object.group", &json!({})).unwrap(), lines)
        };
        add_group(50);
        let (model, lines) = add_group(10);
        assert_eq!(restart_global_edit(&mut session, &model), 2);
        // The matching group keeps its lines until the model group is edited while selected.
        session.execute("select.none", &json!({})).unwrap();
        session.execute("edit.clear", &json!({"ids":lines})).unwrap();
        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        let before = session.execute(QUERY, &json!({})).unwrap();
        let source = before["source"].as_str().unwrap();
        assert_eq!(source.matches("M20 60 L30 60").count(), removed);
        let draft = source.replace("M10 10 L50 10 L50 30 L10 30 Z", "M10 10 L60 10 L60 30 L10 30 Z");

        let start = session.journal.len();
        let walks = vectorcraft_doc::tree_walks();
        assert_eq!(apply_source(&mut session, &before, draft)["changed"], 1);
        let recording = vectorcraft_doc::tree_walks() - walks;
        let committed = session.execute(QUERY, &json!({})).unwrap();
        assert!(!committed["source"].as_str().unwrap().contains("M20 60 L30 60"));
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        let recorded = params["recorded"]["peer_paths"].as_object().unwrap();
        assert_eq!(recorded.values().filter(|path| path.is_null()).count(), removed);

        session.execute("edit.undo", &json!({})).unwrap();
        let walks = vectorcraft_doc::tree_walks();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        let replay = vectorcraft_doc::tree_walks() - walks;
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], committed["source"]);
        (recording, replay)
    }

    #[test]
    fn svg_source_checks_many_removed_peer_paths_without_a_tree_walk_for_each() {
        // The lookup cache may be built again now and then, whatever the number of removed paths.
        let (recording, replay) = tree_walks_for_removed_peer_paths(60);
        assert!(recording <= 3, "recording 60 removed paths walked the drawing {recording} times");
        assert!(replay <= 3, "replaying 60 removed paths walked the drawing {replay} times");
    }

    fn svg_source_agreeing_global_edit_with_rounding(grouped: bool) {
        let mut session = editing_session();
        let mut add_member = |y, sibling_y| {
            let first = session.execute("path.create", &json!({"d":format!("M10 {y} L50 {y}")})).unwrap();
            if !grouped {
                return first["id"].clone();
            }
            let second = session.execute("path.create", &json!({"d":format!("M10 {sibling_y} L50 {sibling_y}")})).unwrap();
            session.execute("select.set", &json!({"ids":[first["id"], second["id"]]})).unwrap();
            session.execute("object.group", &json!({})).unwrap()["id"].clone()
        };
        add_member("10.2", "20.2");
        let model = add_member("10", "20");
        session.execute("select.set", &json!({"ids":[model]})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("M10 10 L50 10", "M10 10.1 L50 10.1").replace("M10 10.2 L50 10.2", "M10 10.3 L50 10.3");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft.clone())["changed"], 2);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        let source = committed["source"].as_str().unwrap();
        assert!(source.contains("L50 10.1\"") && source.contains("L50 10.3\""), "{source}");
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 2);
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], committed["source"]);

        session.execute("edit.undo", &json!({})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let closed_peer = draft.replace("L50 10.3\"", "L50 10.3 Z\"");
        let request = json!({"uid":base["uid"],"revision":base["revision"],"identity":base["identity"],"source":closed_peer});
        let err = session.execute(EDIT, &request).unwrap_err();
        assert!(err.to_string().contains("Global Edit would overwrite an explicit SVG Source path edit"), "{err}");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), base);
    }

    #[test]
    fn svg_source_allows_global_edit_rounding_on_paths() {
        svg_source_agreeing_global_edit_with_rounding(false);
    }

    #[test]
    fn svg_source_allows_global_edit_rounding_on_group_children() {
        svg_source_agreeing_global_edit_with_rounding(true);
    }

    fn scaled_fractional_svg_edit(replay: bool) {
        let mut session = editing_session();
        session.execute("path.create", &json!({"d":"M10 30 L74 30"})).unwrap();
        let model = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"]
            .as_str()
            .unwrap()
            .replace("M10 10 L50 10", "M10 10.1000001 L50 10.1000001")
            .replace("M10 30 L74 30", "M10 30.1600002 L74 30.1600002");
        let start = session.journal.len();
        let result = if replay {
            assert_eq!(apply_source(&mut session, &base, draft)["changed"], 2);
            let action = session.journal_for_action(start);
            let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
            session.execute("edit.undo", &json!({})).unwrap();
            session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
            assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
            session.execute(command, params).unwrap()
        } else {
            assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
            let base = session.execute(QUERY, &json!({})).unwrap();
            apply_source(&mut session, &base, draft)
        };
        assert_eq!(result["changed"], 2);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        let source = committed["source"].as_str().unwrap();
        assert!(source.contains("L50 10.1000001\"") && source.contains("L74 30.1600002\""), "{source}");
    }

    #[test]
    fn svg_source_accepts_scaled_fractional_draft() {
        scaled_fractional_svg_edit(false);
    }

    #[test]
    fn svg_source_replays_scaled_fractional_action() {
        scaled_fractional_svg_edit(true);
    }

    #[test]
    fn svg_source_replays_carrier_and_attached_path_with_global_edit() {
        let mut session = editing_session();
        let carrier = session.execute("path.create", &json!({"d":"M20 20 L60 20"})).unwrap();
        let attached = session.execute("path.create", &json!({"d":"M15 15 L25 15 L25 25 L15 25 Z"})).unwrap();
        session.execute("object.objectsOnPath.attach", &json!({"path":carrier["id"],"ids":[attached["id"]],"pivot":4,"rotate":0})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"]
            .as_str()
            .unwrap()
            .replace("M20 20 L60 20", "M20 30 L60 30")
            .replace("M15 15 L25 15 L25 25 L15 25 Z", "M14 15 L26 15 L26 25 L14 25 Z");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 2);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();

        session.execute("path.create", &json!({"d":"M20 70 Q30 60 40 70"})).unwrap();
        session.execute("path.create", &json!({"d":"M20 90 Q30 80 40 90"})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 2);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        let source = committed["source"].as_str().unwrap();
        assert!(source.contains("M20 30 L60 30") && source.contains("M14 25 L26 25 L26 35 L14 35 Z"), "{source}");
    }

    #[test]
    fn svg_source_rejects_replay_that_moves_an_explicitly_edited_path_via_its_carrier() {
        let mut session = editing_session();
        let carrier = session.execute("path.create", &json!({"d":"M20 20 L60 20"})).unwrap();
        let attached = session.execute("path.create", &json!({"d":"M15 15 L25 15 L25 25 L15 25 Z"})).unwrap();
        let model = session.execute("path.create", &json!({"d":"M20 50 L60 50"})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"]
            .as_str()
            .unwrap()
            .replace("M20 50 L60 50", "M20 60 L60 60")
            .replace("M15 15 L25 15 L25 25 L15 25 Z", "M14 15 L26 15 L26 25 L14 25 Z");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 2);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();

        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        session.execute("object.objectsOnPath.attach", &json!({"path":carrier["id"],"ids":[attached["id"]],"pivot":4,"rotate":0})).unwrap();
        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        let before = session.execute(QUERY, &json!({})).unwrap();
        let history = &session.doc().unwrap().history;
        let (undo, redo) = (history.undo.len(), history.redo.len());

        assert!(session.execute(command, params).unwrap_err().to_string().contains("Global Edit would overwrite an explicit SVG Source path edit"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), before);
        let history = &session.doc().unwrap().history;
        assert_eq!((history.undo.len(), history.redo.len()), (undo, redo));
    }

    #[test]
    fn svg_source_rejects_a_draft_when_global_edit_snaps_the_peer_to_a_different_pixel() {
        let mut session = editing_session();
        session.paint.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        session.paint.stroke = vectorcraft_color::Paint::None;
        let peer = session.execute("path.create", &json!({"d":"M10 30 L26 30"})).unwrap();
        let model = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        for id in [&peer["id"], &model["id"]] {
            session.execute("object.setPixelAligned", &json!({"id":id,"on":true})).unwrap();
        }
        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"]
            .as_str()
            .unwrap()
            .replace("M10 10 L50 10", "M10 11.2500026 L50 11.2500026")
            .replace("M10 30 L26 30", "M10 30.500001 L26 30.500001");
        let request = json!({"uid":base["uid"],"revision":base["revision"],"identity":base["identity"],"source":draft});
        let history = &session.doc().unwrap().history;
        let (undo, redo) = (history.undo.len(), history.redo.len());

        assert!(session.execute(EDIT, &request).unwrap_err().to_string().contains("Global Edit would overwrite an explicit SVG Source path edit"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), base);
        let history = &session.doc().unwrap().history;
        assert_eq!((history.undo.len(), history.redo.len()), (undo, redo));
    }

    #[test]
    fn svg_source_accepts_agreeing_fractional_global_edits_on_pixel_aligned_paths() {
        for replay in [false, true] {
            let mut session = editing_session();
            session.paint.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
            session.paint.stroke = vectorcraft_color::Paint::None;
            let peer = session.execute("path.create", &json!({"d":"M10 30 L50 30"})).unwrap();
            let model = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
            let fractional = |source: &str| source.replace("M10 10 L50 10", "M10 10.25 L60 10.25").replace("M10 30 L50 30", "M10 30.25 L60 30.25");

            for id in [&peer["id"], &model["id"]] {
                session.execute("object.setPixelAligned", &json!({"id":id,"on":true})).unwrap();
            }
            let action = if replay {
                let original = session.execute(QUERY, &json!({})).unwrap();
                let start = session.journal.len();
                apply_source(&mut session, &original, fractional(original["source"].as_str().unwrap()));
                let action = session.journal_for_action(start);
                session.execute("edit.undo", &json!({})).unwrap();
                action
            } else {
                Vec::new()
            };
            session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
            assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
            let base = session.execute(QUERY, &json!({})).unwrap();
            let result = if replay {
                let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
                session.execute(command, params).unwrap()
            } else {
                apply_source(&mut session, &base, fractional(base["source"].as_str().unwrap()))
            };
            assert_eq!(result["changed"], 2);
            let committed = session.execute(QUERY, &json!({})).unwrap();
            let source = committed["source"].as_str().unwrap();
            assert!(source.contains("M10 10 L60 10\"") && source.contains("M10 30 L60 30\""), "{source}");
            session.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], base["source"]);
        }
    }

    #[test]
    fn svg_source_replays_scaled_pixel_aligned_global_edit_after_undo() {
        let mut session = editing_session();
        session.paint.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        session.paint.stroke = vectorcraft_color::Paint::None;
        let peer = session.execute("path.create", &json!({"d":"M10 30 L74 30"})).unwrap();
        let model = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        for id in [&peer["id"], &model["id"]] {
            session.execute("object.setPixelAligned", &json!({"id":id,"on":true})).unwrap();
        }
        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("M10 10 L50 10", "M10 11.1 L50 11.1").replace("M10 30 L74 30", "M10 31.76 L74 31.76");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 2);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        let source = committed["source"].as_str().unwrap();
        assert!(source.contains("M10 11 L50 11") && source.contains("M10 32 L74 32"), "{source}");
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], base["source"]);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 2);
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], committed["source"]);
    }

    #[test]
    fn svg_source_rejects_replay_when_pixel_alignment_changes_the_result() {
        let mut session = editing_session();
        session.paint.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        session.paint.stroke = vectorcraft_color::Paint::None;
        let made = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        session.execute("object.setPixelAligned", &json!({"id":made["id"],"on":true})).unwrap();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let source = base["source"].as_str().unwrap();
        let draft = source.replace("M10 10 L50 10", "M10 11.25 L50 11.25");
        assert_ne!(draft, source);
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        assert!(committed["source"].as_str().unwrap().contains("M10 11 L50 11"));
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };

        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("object.setPixelAligned", &json!({"id":made["id"],"on":false})).unwrap();
        let before = session.execute(QUERY, &json!({})).unwrap();
        assert_eq!(before["source"], base["source"]);
        let undo = session.doc().unwrap().history.undo.len();
        let error = session.execute(command, params).unwrap_err();
        assert!(error.to_string().contains("different path from the recording"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), before);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo);
    }

    #[test]
    fn svg_source_replays_submitted_geometry_when_model_snaps_before_its_scaled_peer() {
        let mut session = editing_session();
        session.paint.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        session.paint.stroke = vectorcraft_color::Paint::None;
        let peer = session.execute("path.create", &json!({"d":"M10 30 L90 30"})).unwrap();
        let model = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        for id in [&peer["id"], &model["id"]] {
            session.execute("object.setPixelAligned", &json!({"id":id,"on":true})).unwrap();
        }
        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft =
            base["source"].as_str().unwrap().replace("M10 10 L50 10", "M10 11.375 L50 11.375").replace("M10 30 L90 30", "M10 32.75 L90 32.75");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 2);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        let source = committed["source"].as_str().unwrap();
        assert!(source.contains("M10 11 L50 11") && source.contains("M10 33 L90 33"), "{source}");
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], base["source"]);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 2);
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], committed["source"]);
    }

    fn pixel_aligned_global_edit_pair() -> Session {
        let mut session = editing_session();
        session.paint.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        session.paint.stroke = vectorcraft_color::Paint::None;
        let peer = session.execute("path.create", &json!({"d":"M10 30 L90 30"})).unwrap();
        let model = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        for id in [&peer["id"], &model["id"]] {
            session.execute("object.setPixelAligned", &json!({"id":id,"on":true})).unwrap();
        }
        session.execute("select.set", &json!({"ids":[model["id"]]})).unwrap();
        session
    }

    #[test]
    fn svg_source_replays_a_snapped_back_model_edit_on_its_peer() {
        let mut session = pixel_aligned_global_edit_pair();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("M10 10 L50 10", "M10 10.375 L50 10.375");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        let source = committed["source"].as_str().unwrap();
        assert!(source.contains("M10 10 L50 10\"") && source.contains("M10 31 L90 31\""), "{source}");
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], base["source"]);
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], committed["source"]);
        let undo = session.doc().unwrap().history.undo.len();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo);
    }

    #[test]
    fn svg_source_rejects_replay_that_misses_a_recorded_peer_change() {
        let mut session = pixel_aligned_global_edit_pair();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("M10 10 L50 10", "M10 10.375 L50 10.375");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("select.globalEdit", &json!({})).unwrap();
        let before = session.execute(QUERY, &json!({})).unwrap();
        assert_eq!(before["source"], base["source"]);
        let undo = session.doc().unwrap().history.undo.len();
        let journal = session.journal.len();

        let error = session.execute(command, params).unwrap_err();
        assert!(error.to_string().contains("different path from the recording"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), before);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo);
        assert_eq!(session.journal.len(), journal);
    }

    #[test]
    fn svg_source_omits_a_fully_snapped_back_draft_from_actions() {
        let mut session = pixel_aligned_global_edit_pair();
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("M10 10 L50 10", "M10 10.375 L50 10.375");
        let params = json!({
            "uid":base["uid"],"revision":base["revision"],"identity":base["identity"],"baseSource":base["source"],"source":draft,
        });
        let start = session.journal.len();
        let undo = session.doc().unwrap().history.undo.len();
        assert_eq!(session.execute(EDIT, &params).unwrap()["changed"], 0);
        assert!(session.journal_for_action(start).is_empty());

        session.begin_interaction("Edit SVG Source").unwrap();
        assert_eq!(session.preview(EDIT, &params).unwrap()["changed"], 0);
        session.commit_interaction().unwrap();
        assert!(session.journal_for_action(start).is_empty());

        let batch = json!({"commands":[{"command":EDIT,"params":params}]});
        assert_eq!(session.execute("command.batch", &batch).unwrap()["results"][0]["changed"], 0);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded batch") };
        assert_eq!(command, "command.batch");
        assert_eq!(params["commands"], json!([]));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], base["source"]);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo);
    }

    #[test]
    fn svg_source_preserves_independent_child_edits_in_global_edit_groups() {
        let mut session = editing_session();
        let mut add_group = |y| {
            let first = session.execute("path.create", &json!({"d":format!("M10 {y} L50 {y}")})).unwrap();
            let y = y + 10;
            let second = session.execute("path.create", &json!({"d":format!("M10 {y} L50 {y}")})).unwrap();
            session.execute("select.set", &json!({"ids":[first["id"], second["id"]]})).unwrap();
            session.execute("object.group", &json!({})).unwrap()["id"].clone()
        };
        add_group(50);
        let selected = add_group(10);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let draft = base["source"].as_str().unwrap().replace("L50 10", "L60 10").replace("L50 60", "L70 60");
        let start = session.journal.len();
        apply_source(&mut session, &base, draft.clone());
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("select.set", &json!({"ids":[selected]})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);

        for replay in [false, true] {
            let base = session.execute(QUERY, &json!({})).unwrap();
            let result = if replay { session.execute(command, params).unwrap() } else { apply_source(&mut session, &base, draft.clone()) };
            assert_eq!(result["changed"], 2);
            let after = session.execute(QUERY, &json!({})).unwrap();
            let source = after["source"].as_str().unwrap();
            for end in ["L60 10", "L50 20", "L60 50", "L70 60"] {
                assert!(source.contains(end), "{source}");
            }
            session.execute("edit.undo", &json!({})).unwrap();
        }
    }

    #[test]
    fn recorded_svg_edit_rejects_an_oversized_global_edit_result() {
        let mut session = editing_session();
        session.execute("path.create", &json!({"d":"M10 30 L50 30"})).unwrap();
        session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        // One expanded path fits in SVG Source. Two copies from Global Edit exceed the limit.
        let long_path = format!("M10 10 L50 10 L1000000.25 1000000.25 {}", "h1 v1 h-1 v-1 ".repeat(7_500));
        let draft = original["source"].as_str().unwrap().replace("M10 10 L50 10", &long_path);
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        let before = session.execute(QUERY, &json!({})).unwrap();
        let st = session.doc().unwrap();
        let history = (st.history.undo.len(), st.history.redo.len());
        let selection = st.selection.clone();
        let journal = session.journal.len();
        let result = session.execute(command, params);
        assert!(matches!(result, Err(error) if error.to_string().contains("1 MiB")));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), before);
        let st = session.doc().unwrap();
        assert_eq!((st.history.undo.len(), st.history.redo.len()), history);
        assert_eq!(st.selection, selection);
        assert_eq!(session.journal.len(), journal);

        session.execute("select.globalEdit", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        let after = session.execute(QUERY, &json!({})).unwrap();
        assert!(after["source"].as_str().unwrap().contains("M10 30 L50 30"));
    }

    #[test]
    fn renaming_a_projected_id_preserves_the_other_objects_id_through_undo() {
        let mut session = editing_session();
        let renamed = add_named_path(&mut session, "C", None);
        let other = add_named_path(&mut session, "C", None);
        let link = add_named_path(&mut session, "Link", None);
        session
            .edit("Link to the second path", |doc, _| {
                doc.node_mut(other).unwrap().locked = true;
                doc.node_mut(link).unwrap().edit_attrs(|attrs| attrs.url = "#C-2".into());
                Ok(())
            })
            .unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert!(marked_element(source, renamed).contains("id=\"C\""));
        assert!(marked_element(source, other).contains("id=\"C-2\""));
        assert!(source.contains("xlink:href=\"#C-2\""));

        let draft = source.replacen("id=\"C\"", "id=\"D\"", 1);
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let current = session.execute(QUERY, &json!({})).unwrap();
        let source = current["source"].as_str().unwrap();
        assert!(marked_element(source, renamed).contains("id=\"D\""));
        assert!(marked_element(source, other).contains("id=\"C-2\""), "the untouched object's emitted ID is preserved");
        assert!(source.contains("xlink:href=\"#C-2\""));
        let doc = &session.doc().unwrap().doc;
        assert!(doc.node(other).unwrap().extras().attrs.as_deref().and_then(|attrs| attrs.svg_id.as_ref()).is_none());
        let exported = vectorcraft_svg::export(doc, &ExportOptions::default());
        assert!(exported.contains("id=\"C-2\"") && exported.contains("xlink:href=\"#C-2\""));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], original["source"]);
    }

    #[test]
    fn svg_source_rejects_id_edits_that_break_fragment_links() {
        let mut session = editing_session();
        add_named_path(&mut session, "Old", None);
        let link = add_named_path(&mut session, "Link", None);
        for url in ["#Old", "#%4Fld"] {
            session
                .edit("Link to the path", |doc, _| {
                    let node = doc.node_mut(link).unwrap();
                    node.visible = url == "#Old";
                    node.edit_attrs(|attrs| attrs.url = url.into());
                    Ok(())
                })
                .unwrap();
            let base = session.execute(QUERY, &json!({})).unwrap();
            let undo = session.doc().unwrap().history.undo.len();
            for id in ["New", ""] {
                let draft = base["source"].as_str().unwrap().replace("id=\"Old\"", &format!("id=\"{id}\""));
                let request = json!({"uid":base["uid"],"revision":base["revision"],"identity":base["identity"],"source":draft});
                let error = session.execute(EDIT, &request).unwrap_err().to_string();
                assert!(error.contains("would break a link"), "{error}");
                assert_eq!(session.execute(QUERY, &json!({})).unwrap(), base);
                assert_eq!(session.doc().unwrap().history.undo.len(), undo);
            }
        }
    }

    #[test]
    fn svg_source_round_trips_explicit_ids_that_look_generated() {
        for id in ["u0123456789-Logo", "brand-Logo"] {
            let mut session = editing_session();
            add_named_path(&mut session, "Logo", None);
            let base = session.execute(QUERY, &json!({})).unwrap();
            let draft = base["source"].as_str().unwrap().replace("id=\"Logo\"", &format!("id=\"{id}\""));
            assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
            let svg = vectorcraft_svg::export(&session.doc().unwrap().doc, &ExportOptions::default());
            let imported = vectorcraft_svg::import(&svg).unwrap();
            let exported = vectorcraft_svg::export(&imported, &ExportOptions::default());
            assert!(exported.contains(&format!("id=\"{id}\" data-name=\"Logo\"")), "{exported}");
        }
    }

    #[test]
    fn svg_source_round_trips_the_full_class_list() {
        let mut session = editing_session();
        add_named_path(&mut session, "Logo", None);
        let base = session.execute(QUERY, &json!({})).unwrap();
        let classes = (1..=128).map(|n| format!("class-{n}")).collect::<Vec<_>>().join(" ");
        let attr = format!("class=\"{classes}\"");
        let source = base["source"].as_str().unwrap();
        let oversized = source.replace("id=\"Logo\"", &format!("id=\"Logo\" class=\"{classes} class-129\""));
        let request = json!({"uid":base["uid"],"revision":base["revision"],"identity":base["identity"],"source":oversized});
        assert!(session.execute(EDIT, &request).unwrap_err().to_string().contains("up to 128 classes"));

        let draft = source.replace("id=\"Logo\"", &format!("id=\"Logo\" {attr}"));
        assert_eq!(apply_source(&mut session, &base, draft)["changed"], 1);
        let svg = vectorcraft_svg::export(&session.doc().unwrap().doc, &ExportOptions::default());
        let imported = vectorcraft_svg::import(&svg).unwrap();
        let exported = vectorcraft_svg::export(&imported, &ExportOptions::default());
        assert!(exported.contains(&attr), "{exported}");
    }

    #[test]
    fn replay_accepts_canonical_classes_and_a_cleared_id() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Original", Some("custom-id"));
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let draft = source.replace("id=\"custom-id\"", "id=\"\" class=\"brand  primary\"");
        let recording = session.journal.len();
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(recording);
        let (command, params) = &action[0];
        let current = session.execute(QUERY, &json!({})).unwrap();
        let projected = marked_element(current["source"].as_str().unwrap(), id);
        assert!(projected.contains("class=\"brand primary\""));
        assert!(!projected.contains("id=\""));
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0, "canonical output counts as already applied");
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
    }

    #[test]
    fn an_id_edit_preserves_hidden_assignments_and_can_clear_a_visible_id() {
        let mut session = editing_session();
        let first = add_named_path(&mut session, "C", None);
        let hidden = add_named_path(&mut session, "C", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let draft = original["source"].as_str().unwrap().replacen("id=\"C\"", "id=\"D\"", 1);
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        assert_eq!(session.doc().unwrap().doc.svg_source_id(hidden, "C"), Some("C-2"));
        session
            .edit("Hide the second path", |doc, _| {
                doc.node_mut(hidden).unwrap().visible = false;
                Ok(())
            })
            .unwrap();
        let current = session.execute(QUERY, &json!({})).unwrap();
        let source = current["source"].as_str().unwrap();
        assert!(!source.contains(&format!("data-vc-source-node=\"{}\"", hidden.0)));
        let collision = source.replacen("id=\"D\"", "id=\"C-2\" class=\"collision\"", 1);
        let request = json!({"uid": current["uid"], "revision": current["revision"], "identity": current["identity"], "source": collision});
        let recorded = session.journal.len();
        let error = session.execute(EDIT, &request).unwrap_err().to_string();
        assert!(error.contains("ID is already assigned"), "{error}");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), current);
        assert_eq!(session.journal.len(), recorded);
        assert_eq!(session.doc().unwrap().doc.svg_source_id(hidden, "C"), Some("C-2"));

        let draft = source.replacen("id=\"D\"", "id=\"E\"", 1);
        assert_eq!(apply_source(&mut session, &current, draft)["changed"], 1);
        assert_eq!(session.doc().unwrap().doc.svg_source_id(hidden, "C"), Some("C-2"));
        session
            .edit("Show the second path", |doc, _| {
                doc.node_mut(hidden).unwrap().visible = true;
                Ok(())
            })
            .unwrap();
        let current = session.execute(QUERY, &json!({})).unwrap();
        let source = current["source"].as_str().unwrap();
        assert!(marked_element(source, hidden).contains("id=\"C-2\""));
        let draft = source.replacen("id=\"E\"", "id=\"\"", 1);
        assert_eq!(apply_source(&mut session, &current, draft)["changed"], 1);
        assert!(session.doc().unwrap().doc.svg_source_id(first, "E").is_none());
        let cleared = session.execute(QUERY, &json!({})).unwrap();
        assert!(!marked_element(cleared["source"].as_str().unwrap(), first).contains("id=\""));
    }

    #[test]
    fn retained_projected_ids_survive_saving_and_do_not_follow_pasted_or_removed_nodes() {
        let mut session = editing_session();
        let renamed = add_named_path(&mut session, "C", None);
        let retained = add_named_path(&mut session, "C", None);
        assert!(serde_json::to_value(&*session.doc().unwrap().doc).unwrap().get("svg_source_ids").is_none());
        let original = session.execute(QUERY, &json!({})).unwrap();
        let draft = original["source"].as_str().unwrap().replacen("id=\"C\"", "id=\"D\"", 1);
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let saved = session.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap();

        let mut reopened = Session::new();
        reopened.execute("document.open", &json!({"name": "identity.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();
        let projected = reopened.execute(QUERY, &json!({})).unwrap();
        let source = projected["source"].as_str().unwrap();
        assert!(marked_element(source, renamed).contains("id=\"D\""));
        assert!(marked_element(source, retained).contains("id=\"C-2\""), "the unchanged ID survives native save and reopen");

        reopened.execute("select.set", &json!({"ids": [retained.0]})).unwrap();
        reopened.execute("edit.copy", &json!({})).unwrap();
        let pasted = reopened.execute("edit.paste", &json!({})).unwrap();
        let copy = NodeId(pasted["ids"][0].as_u64().unwrap());
        assert_ne!(copy, retained);
        assert!(reopened.doc().unwrap().doc.svg_source_id(copy, "C").is_none());
        let projected = reopened.execute(QUERY, &json!({})).unwrap();
        let source = projected["source"].as_str().unwrap();
        assert!(marked_element(source, retained).contains("id=\"C-2\""));
        assert!(!marked_element(source, copy).contains("id=\"C-2\""), "the copied object allocates its own ID");

        reopened.execute("select.set", &json!({"ids": [retained.0]})).unwrap();
        reopened.execute("edit.clear", &json!({})).unwrap();
        let new_path = add_named_path(&mut reopened, "C-2", None);
        let projected = reopened.execute(QUERY, &json!({})).unwrap();
        assert!(marked_element(projected["source"].as_str().unwrap(), new_path).contains("id=\"C-2\""));
        let saved = reopened.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap();
        reopened.execute("document.open", &json!({"name": "after-delete.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();
        assert!(reopened.doc().unwrap().doc.node(retained).is_none());
        assert!(reopened.doc().unwrap().doc.svg_source_id(retained, "C").is_none(), "retained IDs for removed nodes are omitted when saving");
        let projected = reopened.execute(QUERY, &json!({})).unwrap();
        assert!(marked_element(projected["source"].as_str().unwrap(), new_path).contains("id=\"C-2\""));
    }

    /// The source of a document with more symbols in one another than the writer puts in a file comes with a
    /// warning. The one of a plain rectangle comes with an empty list.
    #[test]
    fn the_source_comes_with_what_it_leaves_out() {
        use vectorcraft_doc::Symbol;
        for (levels, want) in [(0, json!([])), (52, json!(["symbols nested too deep in one another are left out"]))] {
            let mut session = editing_session();
            let made = session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            let square = NodeId(made["id"].as_u64().unwrap());
            session
                .edit("Nest symbols", |doc, _| {
                    for level in 0..levels {
                        let mut art = doc.node(square).unwrap().clone();
                        art.id = doc.alloc_id();
                        let symbol = format!("Level {level}");
                        doc.symbols.push(Symbol { dynamic: false, name: symbol.clone(), art: Arc::new(art) });
                        let kind = NodeKind::SymbolInstance { symbol, xf: craft_geom::Affine::IDENTITY };
                        *doc.node_mut(square).unwrap() = Node::new(square, kind);
                    }
                    Ok(())
                })
                .unwrap();
            let projected = session.execute(QUERY, &json!({})).unwrap();
            assert_eq!(projected["warnings"], want, "{levels} symbols in one another");
        }
    }

    /// Symbols nested 49 deep, as many as the SVG writer puts in one another, are in the SVG Source that a
    /// thread with a 640 KB stack asks for, and so are 30 that draw no deeper than one is sized for.
    #[test]
    fn deeply_nested_symbols_are_in_the_source_on_a_small_stack() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Symbol};
        for (levels, grouped) in [(49, true), (30, false)] {
            let mut doc = Document::new(100.0, 100.0);
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
            let mut art = Node::path(doc.alloc_id(), square, Appearance::basic(Paint::solid(Color::rgb8(0, 255, 0)), Paint::None, 0.0));
            for level in 0..levels {
                let symbol = format!("s{level}");
                if grouped {
                    art = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
                }
                doc.symbols.push(Symbol { dynamic: false, name: symbol.clone(), art: Arc::new(art) });
                art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol, xf: craft_geom::Affine::IDENTITY });
            }
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), usize::MAX, art).unwrap();
            assert_eq!(vectorcraft_doc::depth::draws_past_max_depth(&doc), grouped, "{levels} levels");
            let source = move || checked_projection(&doc, QUERY).map(|projection| projection.source).map_err(|e| e.to_string());
            let source = std::thread::Builder::new().stack_size(640 << 10).spawn(source).unwrap().join().unwrap().unwrap();
            assert!(source.contains("#00ff00"), "the art of the innermost of {levels} symbols is written: {source}");
        }
    }

    /// So are 30 symbols nested in one another in a placed file.
    #[test]
    fn nested_symbols_of_a_placed_file_are_in_the_source_on_a_small_stack() {
        let doc = super::super::rasterfx::placing_nested_symbols("svg-source-symbols-30", 30);
        let source = move || checked_projection(&doc, QUERY).map(|projection| projection.source).map_err(|e| e.to_string());
        let source = std::thread::Builder::new().stack_size(640 << 10).spawn(source).unwrap().join().unwrap().unwrap();
        assert!(source.contains("#00ff00"), "the art of the innermost symbol is written: {source}");
    }

    /// They count too when the source is the first to read the placed file, linked or held by the document.
    #[test]
    fn nested_symbols_of_a_placed_file_that_nothing_has_read_get_a_deep_stack() {
        let dir = vectorcraft_testkit::TempDir::new("svg-source-placed-symbols");
        // The first session sets how placed files are read.
        let _session = Session::new();
        for (levels, stored, moves) in [(8, false, false), (9, false, true), (10, true, true)] {
            let doc = super::super::rasterfx::placing_unread_symbols(&dir, levels, stored);
            let here = std::thread::current().id();
            let there = super::super::rasterfx::on_deep_stack_for_svg_with_files(&doc, || std::thread::current().id());
            assert_eq!(there != here, moves, "{levels} levels");
            let source = checked_projection(&doc, QUERY).map(|projection| projection.source).map_err(|e| e.to_string()).unwrap();
            assert!(source.contains("#00ff00"), "{levels} levels: {source}");
        }
    }

    #[test]
    fn clearing_a_custom_svg_id_falls_back_to_the_name_in_normal_export() {
        let mut session = editing_session();
        add_named_path(&mut session, "NamedPath", Some("custom-id"));
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert!(source.contains("id=\"custom-id\""));
        let draft = source.replacen(" id=\"custom-id\"", "", 1);
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let edited = session.execute(QUERY, &json!({})).unwrap();
        let source = edited["source"].as_str().unwrap();
        assert!(!source.contains("id=\"custom-id\"") && !source.contains("id=\"NamedPath\""));
        let doc = &session.doc().unwrap().doc;
        let exported = vectorcraft_svg::export(doc, &ExportOptions::default());
        assert!(exported.contains("id=\"NamedPath\""), "normal export falls back to the object name");
    }
}
