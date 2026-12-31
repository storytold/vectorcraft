impl Harness {
    /// The rect of the node labeled `label` in the last frame.
    pub(super) fn labeled(&self, label: &str) -> Option<Rect> {
        self.nodes
            .iter()
            .filter(|(_, node)| node.label() == Some(label))
            .find_map(|(_, node)| node.bounds())
            .map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
    }

    fn spectrum(&self) -> Rect {
        self.labeled("Color Ramp").expect("the spectrum is drawn")
    }

    /// The rects of the Recent Colors chips, in their order.
    fn recent_chips(&self) -> Vec<Rect> {
        let list = self.nodes.iter().find(|(_, node)| node.role() == egui::accesskit::Role::ListBox && node.label() == Some("Recent Colors"));
        let (_, list) = list.expect("the Recent Colors list is drawn");
        let bounds = |chip| self.nodes.iter().find(|(id, _)| id == chip).and_then(|(_, node)| node.bounds());
        let chips = list.children().iter().filter_map(bounds);
        chips.map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))).collect()
    }
}
