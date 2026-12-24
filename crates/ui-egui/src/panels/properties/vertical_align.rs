//! Area type's vertical alignment in its frame (#3759): the Align Top, Align Center, Align Bottom
//! and Justify Vertically buttons of the Properties panel's Paragraph section and of the Control
//! panel. Per the public documentation they align area type with one row and one column that isn't
//! threaded ([Align text](https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/align-text.html)),
//! so they are turned off when a selected frame has rows or columns or is threaded.

use craft::behavior::{IconId, Mixed};
use craft::ui::buttons::ToggleButton;
use craft::ui::contract::{Bind, Props as _, Show as _};
use egui::Ui;
use serde_json::json;
use std::collections::HashSet;
use vectorcraft_doc::{NodeId, NodeKind, TextKind, VerticalAlign};

use crate::VectorcraftApp;

/// The vertical alignment the selected area type shows, and whether the buttons can change it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shown {
    /// The alignment every selected frame shares; `None` when they differ.
    pub(crate) shared: Option<VerticalAlign>,
    /// Every selected frame has one row and one column and isn't threaded.
    pub(crate) enabled: bool,
}

#[cfg(test)]
thread_local! {
    static THREAD_MEMBER_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn thread_members(threads: &[Vec<NodeId>]) -> impl Iterator<Item = NodeId> + '_ {
    let members = threads.iter().filter(|thread| thread.len() > 1).flatten().copied();
    #[cfg(test)]
    let members = members.inspect(|_| THREAD_MEMBER_VISITS.with(|count| count.set(count.get() + 1)));
    members
}

/// The vertical alignment of the selected area type (and area type in selected groups, the frames
/// `text.areaOptions` changes); `None` when no area type is selected.
pub(crate) fn shown(app: &VectorcraftApp) -> Option<Shown> {
    let st = app.session.active()?;
    let threads = &st.doc.text_threads;
    // Keep the common single-frame selection allocation-free. Only additional distinct frames
    // need the set, and the thread scan matters only if the selection can use the buttons.
    let mut first_frame = None;
    let mut additional_frames = HashSet::new();
    let mut out: Option<Shown> = None;
    for n in st.selection.objects.iter().filter_map(|id| st.doc.node(*id)) {
        n.walk(&mut |c| {
            let NodeKind::Text(t) = &c.kind else { return };
            if !matches!(t.kind, TextKind::Area { .. }) {
                return;
            }
            let alignment = t.area.vertical_align;
            let shown = out.get_or_insert(Shown { shared: Some(alignment), enabled: true });
            shown.shared = shown.shared.filter(|current| *current == alignment);
            shown.enabled &= t.area.rows <= 1 && t.area.columns <= 1;
            if shown.enabled && !threads.is_empty() {
                let first = *first_frame.get_or_insert(c.id);
                if first != c.id {
                    additional_frames.insert(c.id);
                }
            }
        });
    }
    let mut shown = out?;
    if shown.enabled
        && let Some(first) = first_frame
    {
        shown.enabled = !thread_members(threads).any(|member| member == first || additional_frames.contains(&member));
    }
    Some(shown)
}

/// The four buttons for the selected area type: the shared alignment shows selected; a click sets
/// it on every selected frame in one undo step (`text.areaOptions {verticalAlign}`, as Area Type
/// Options does, each frame keeping its other options). Turned off for frames with rows or columns
/// and threaded ones; nothing shows without area type. Returns whether the buttons were drawn.
pub(crate) fn buttons(app: &mut VectorcraftApp, ui: &mut Ui) -> bool {
    let Some(s) = shown(app) else { return false };
    buttons_showing(app, ui, s);
    true
}

/// [`buttons`] for `s`, which [`shown`] read from `app` as it is.
pub(crate) fn buttons_showing(app: &mut VectorcraftApp, ui: &mut Ui, s: Shown) {
    for (a, icon, tip, id) in [
        (VerticalAlign::Top, "dc-al-top", tl!("Align Top"), "top"),
        (VerticalAlign::Center, "dc-al-vcenter", tl!("Align Center"), "center"),
        (VerticalAlign::Bottom, "dc-al-bottom", tl!("Align Bottom"), "bottom"),
        (VerticalAlign::Justify, "dc-dist-vcenter", tl!("Justify Vertically"), "justify"),
    ] {
        let on = s.shared.map_or(Mixed::Mixed, |shared| Mixed::Same(shared == a));
        let out = ToggleButton::new(tip, Bind::given(on)).icon(IconId::new(icon)).icon_only().enabled(s.enabled).show(ui);
        if out.events.committed().is_some()
            && let Err(e) = app.run("text.areaOptions", json!({ "verticalAlign": id }))
        {
            app.status(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use vectorcraft_doc::Node;
    use vectorcraft_engine::Session;

    fn selected_and_threaded_frames(count: usize) -> (VectorcraftApp, NodeId) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let template_id = app.run("text.create", json!({"x": 10, "y": 10, "text": "Area", "area": {"width": 100, "height": 100}})).unwrap()["id"]
            .as_u64()
            .map(NodeId)
            .unwrap();
        let state = app.session.doc_mut().unwrap();
        let doc = Arc::make_mut(&mut state.doc);
        let template = doc.node(template_id).unwrap().clone();
        let mut new_frame = || {
            let mut frame = template.clone();
            frame.id = doc.alloc_id();
            Arc::new(frame)
        };
        let selected: Vec<_> = (0..count).map(|_| new_frame()).collect();
        let last_selected = selected.last().unwrap().id;
        let unselected: Vec<_> = (0..2 * count).map(|_| new_frame()).collect();
        doc.text_threads = unselected.as_chunks::<2>().0.iter().map(|[first, second]| vec![first.id, second.id]).collect();
        doc.text_threads.push(vec![selected[0].id]);
        let layer = doc.default_layer();
        let unselected_group = doc.alloc_id();
        doc.insert(layer, 0, Node::group(unselected_group, unselected)).unwrap();
        let selected_group = doc.alloc_id();
        doc.insert(layer, 0, Node::group(selected_group, selected)).unwrap();
        app.run("select.set", json!({"ids": [selected_group.0]})).unwrap();
        (app, last_selected)
    }

    #[test]
    fn vertical_alignment_scans_thread_members_once_for_selected_area_frames() {
        for count in [64, 128] {
            let (mut app, last_selected) = selected_and_threaded_frames(count);
            THREAD_MEMBER_VISITS.with(|visits| visits.set(0));
            assert_eq!(shown(&app), Some(Shown { shared: Some(VerticalAlign::Top), enabled: true }));
            let visits = THREAD_MEMBER_VISITS.with(|count| count.get());
            assert_eq!(visits, 2 * count, "the disjoint threads should be scanned once for {count} selected frames");
            let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
            doc.text_threads[count - 1][1] = last_selected;
            assert_eq!(shown(&app), Some(Shown { shared: Some(VerticalAlign::Top), enabled: false }));
        }
    }
}
