fn bounds(node: &egui::accesskit::Node) -> Option<Rect> {
    node.bounds().map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
}

/// The bounds of every node of `role` named `label` in the last frame.
pub(super) fn all_named(h: &Harness, label: &str, role: Role) -> Vec<Rect> {
    h.nodes.iter().filter(|(_, n)| n.role() == role && n.label() == Some(label)).filter_map(|(_, n)| bounds(n)).collect()
}

/// The bounds of the one node of `role` named `label` in the last frame.
#[track_caller]
pub(super) fn one_named(h: &Harness, label: &str, role: Role) -> Rect {
    let found = all_named(h, label, role);
    assert_eq!(found.len(), 1, "one {role:?} is named {label:?}: {found:?}");
    found[0]
}
