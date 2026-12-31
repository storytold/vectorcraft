//! The document canvas's screen reader description of its current artwork selection.
//! Artwork with selected anchors, segments or members is described as partially selected.

use std::borrow::Cow;

use craft::ui::runtime::access::{Politeness, announce};
use craft_geom::{Affine, Point, Rect};
use egui::Response;
use vectorcraft_doc::hit::drawn_transform;
use vectorcraft_doc::{NodeId, Selection, Unit};
use vectorcraft_effects::preview::{BrushBoxes, Measure, shown_bounds_in_with};
use vectorcraft_engine::DocState;

use crate::{VectorcraftApp, doc_windows, i18n};

/// Keep the canvas focus announcement short when Select All covers many paths.
const DESCRIBED_OBJECTS: usize = 6;

#[derive(PartialEq)]
struct SelectionKey {
    language: i18n::Lang,
    xml_names: bool,
    measure: Measure,
    plugin_revision: Option<u64>,
    /// The stroke trimming key when measuring preview bounds.
    trim: Option<u64>,
}

#[derive(Clone, Copy, PartialEq)]
struct RulerKey {
    origin: Point,
    units: Unit,
    pixel_aspect: f64,
}

struct DescribedObject {
    label: String,
    bounds: Option<Rect>,
    /// The bounds leave out brush art, past the most one description measures.
    approximate: bool,
    scope: PartialScope,
}

pub(crate) struct SelectionDescription {
    key: SelectionKey,
    revision: u64,
    preview: bool,
    selection: Vec<NodeId>,
    scope: SelectionScope,
    committed: Option<(Vec<NodeId>, SelectionScope)>,
    objects: Vec<DescribedObject>,
    rulers: RulerKey,
    text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PartialScope {
    Whole,
    Anchors,
    Segments,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SelectionScope {
    partial: [PartialScope; DESCRIBED_OBJECTS],
    more_partial: bool,
}

impl SelectionScope {
    fn of(selection: &Selection) -> Self {
        let ids = &selection.objects[..selection.objects.len().min(DESCRIBED_OBJECTS)];
        let member_group = selection.on_path_member.and_then(|_| selection.objects.first());
        let instance = selection.symbol_part.as_ref().map(|part| part.instance);
        let partial = std::array::from_fn(|i| {
            let Some(id) = ids.get(i) else {
                return PartialScope::Whole;
            };
            // Segment endpoints are stored in anchors for movement, but are not anchor picks.
            if selection.segments.contains_key(id) {
                PartialScope::Segments
            } else if selection.partial(*id).is_some() {
                PartialScope::Anchors
            } else if instance == Some(*id) || member_group == Some(id) {
                PartialScope::Other
            } else {
                PartialScope::Whole
            }
        });
        // Each map has distinct enclosing IDs. At most six can be in the detailed list, so
        // seven keys suffice to find another partial object without walking the selection.
        let more_partial = selection.objects.len() > DESCRIBED_OBJECTS
            && (selection.anchors.keys().take(DESCRIBED_OBJECTS + 1).any(|id| !ids.contains(id))
                || selection.segments.keys().take(DESCRIBED_OBJECTS + 1).any(|id| !ids.contains(id))
                || instance.is_some_and(|id| !ids.contains(&id))
                || member_group.is_some_and(|id| !ids.contains(id)));
        Self { partial, more_partial }
    }
}

/// The description for each view. Its coordinates match that view's rulers. Reuse the
/// geometry during a pointer preview so a single drag does not repeatedly measure the artwork.
pub(super) fn describe_canvas(app: &mut VectorcraftApp, window: doc_windows::Win, response: &Response, interactive: bool) {
    if !response.ctx.has_accesskit_node(response.id) {
        return;
    }
    let Some(st) = app.session.documents().get(window.0) else {
        return;
    };
    let (units, pixel_aspect, origin) = super::rulers::coordinates(app, window);
    let rulers = RulerKey { origin, units, pixel_aspect };
    let measure = app.session.bounds_measure();
    let key = SelectionKey {
        language: app.ui_language(),
        xml_names: app.session.prefs.identify_objects_by == "xmlId",
        measure,
        plugin_revision: measure.preview.then(vectorcraft_effects::plugin_revision),
        trim: measure.preview.then(vectorcraft_render::effects::stroke::trim_key),
    };
    let selection = &st.selection.objects;
    // Only the displayed artwork's scope matters here, not which individual points are selected.
    let scope = SelectionScope::of(&st.selection);
    let preview = st.interaction.is_some();
    let previous = app.canvas.selection_descriptions.remove(&st.uid);
    let mut description = match previous {
        Some(old)
            if old.key == key && &old.selection == selection && old.scope == scope && (preview || (!old.preview && old.revision == st.revision)) =>
        {
            old
        }
        old => {
            let objects = measure_objects(app, st, &key, scope);
            let text = describe(selection.len(), &objects, &key, &rulers, scope);
            SelectionDescription {
                text,
                objects,
                rulers,
                key,
                revision: st.revision,
                preview,
                selection: selection.clone(),
                scope,
                committed: old.and_then(|old| old.committed),
            }
        }
    };
    if description.rulers != rulers {
        description.text = describe(selection.len(), &description.objects, &description.key, &rulers, description.scope);
        description.rulers = rulers;
    }
    response.ctx.accesskit_node_builder(response.id, |node| node.set_description(description.text.clone()));
    if interactive && !preview {
        let changed = description.committed.as_ref().is_none_or(|(ids, old_scope)| ids != selection || old_scope != &scope);
        let returned = app.canvas.selection_document_uid.is_some_and(|uid| uid != st.uid);
        // A reader can inspect the updated description on entering the canvas. Changes while
        // it stays focused still need a live region, as do changes from outside the canvas.
        if description.committed.is_some() && (changed || returned) && !(response.has_focus() && response.gained_focus()) {
            announce(&response.ctx, &description.text, Politeness::Polite);
        }
        if changed {
            description.committed = Some((selection.clone(), scope));
        }
        app.canvas.selection_document_uid = Some(st.uid);
    }
    app.canvas.selection_descriptions.insert(st.uid, description);
}

/// Measure and name only the bounded detail, once for all views of this document.
fn measure_objects(app: &VectorcraftApp, st: &DocState, key: &SelectionKey, scope: SelectionScope) -> Vec<DescribedObject> {
    let ids = &st.selection.objects;
    if ids.is_empty() {
        return Vec::new();
    }
    // A background canvas must measure in its own fonts, including an empty set that masks
    // the active document's definitions. This guard lives only for a measurement-cache miss.
    let _fonts = app
        .session
        .active()
        .is_none_or(|active| active.uid != st.uid)
        .then(|| vectorcraft_text::FontDb::global().lend_document_composite_fonts(&st.doc.composite_fonts));
    let symbols = st.doc.symbol_boxes();
    let brushes = BrushBoxes::default();
    ids.iter()
        .zip(scope.partial)
        .filter_map(|(id, partial)| {
            let node = st.doc.node(*id)?;
            let kind = i18n::tr(key.language, node.kind_label());
            let name = crate::panels::layers::shown_name(app, node, key.language);
            let generated =
                node.name.is_none() && !matches!(&node.kind, vectorcraft_doc::NodeKind::Text(t) if t.runs.iter().any(|r| !r.text.is_empty()));
            let label = if name == format!("<{kind}>") && generated {
                kind.to_owned()
            } else {
                let name: String = name.chars().take(80).collect();
                format!("{kind}, {name}")
            };
            let frame = drawn_transform(&st.doc, *id);
            let mut shown = Cow::Borrowed(node);
            if frame != Affine::IDENTITY {
                shown.to_mut().transform(frame, false);
            }
            let bounds = shown_bounds_in_with(&symbols, &brushes, &shown, Affine::IDENTITY, key.measure).filter(|b| b.is_finite());
            let approximate = brushes.spent() && vectorcraft_effects::preview::shows_brush_art(&symbols, &shown);
            Some(DescribedObject { label, bounds, approximate, scope: partial })
        })
        .collect()
}

fn describe(count: usize, objects: &[DescribedObject], key: &SelectionKey, rulers: &RulerKey, scope: SelectionScope) -> String {
    if count == 0 {
        return i18n::tr(key.language, "No artwork selected.").into();
    }
    let mut parts = vec![i18n::trn(key.language, count as u64, "{n} object selected.", "{n} objects selected.")];
    for object in objects {
        let mut detail = object.label.clone();
        if let Some(bounds) = object.bounds {
            let length = |v| rulers.units.format(v);
            let x = length((bounds.x0 - rulers.origin.x) / rulers.pixel_aspect);
            let y = length(bounds.y0 - rulers.origin.y);
            let width = length(bounds.width() / rulers.pixel_aspect);
            let height = length(bounds.height());
            let template = i18n::tr(key.language, "X {x}, Y {y}, width {width}, height {height}.");
            detail.push_str(", ");
            detail.push_str(&i18n::fmt(template, &[("x", &x), ("y", &y), ("width", &width), ("height", &height)]));
            if object.approximate {
                detail.push(' ');
                detail.push_str(i18n::tr(key.language, "Approximate bounds."));
            }
        } else {
            detail.push('.');
        }
        if object.scope != PartialScope::Whole {
            detail.push(' ');
            detail.push_str(i18n::tr(key.language, "Partially selected."));
            let category = match object.scope {
                PartialScope::Anchors => Some(i18n::tr(key.language, "Anchors selected.")),
                PartialScope::Segments => Some(i18n::tr(key.language, "Segments selected.")),
                PartialScope::Whole | PartialScope::Other => None,
            };
            if let Some(category) = category {
                detail.push(' ');
                detail.push_str(category);
            }
        }
        parts.push(detail);
    }
    let remaining = count.saturating_sub(DESCRIBED_OBJECTS);
    if remaining > 0 {
        parts.push(i18n::trn(key.language, remaining as u64, "{n} more selected object.", "{n} more selected objects."));
        if scope.more_partial {
            parts.push(i18n::tr(key.language, "Additional artwork is partially selected.").into());
        }
    }
    parts.join(" ")
}
