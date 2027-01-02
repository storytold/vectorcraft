//! Dynamic Text in the Properties panel's Paragraph section: the Dynamic Text checkbox for the
//! selected area type (Block, `type.dynamicText`) and, while it is on, its Word Gap and Line Gap
//! rows ([Dynamic Text overview](https://helpx.adobe.com/photoshop/desktop/text-typography/work-with-dynamic-text/dynamic-text-overview.html)
//! describes Block and its spacing between words and between lines).

use craft::behavior::Mixed; // PLAN: assumed `Mixed` re-export
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, EditResponse, Props as _, Show as _, ShowContainer as _};
use craft::ui::form::Field;
use craft::ui::text::{NumberField, StepArrows};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::{AreaOptions, NodeId, NodeKind, TextKind};

use crate::VectorcraftApp;
use crate::edits::apply_number;
use crate::panels::live_run;

/// What the selected area type shows: whether Block is on in every frame (`None` when they
/// differ), the gaps every frame shares (`None` when they differ), and whether every frame can
/// take it (none is threaded).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shown {
    pub(crate) on: Option<bool>,
    pub(crate) word_gap: Option<f64>,
    pub(crate) line_gap: Option<f64>,
    pub(crate) enabled: bool,
}

/// [`shown_with_target`] without the edit target.
#[cfg(test)]
pub(crate) fn shown(app: &VectorcraftApp) -> Option<Shown> {
    shown_with_target(app).map(|(s, _)| s)
}

/// What the Word Gap and Line Gap fields edit, as their edit target: the document, how many times File › Revert
/// and Undo or Redo and other rollbacks replaced its content (after which a node id can name another object), and the
/// area type frames `type.dynamicText` changes, sorted by id. A field drops an unfinished value when this changes,
/// even where the newly selected frames have the same gap.
type EditTarget = (u64, u64, u64, u64, Vec<NodeId>);

/// Dynamic Text of the selected area type (and area type in selected groups), and the [`EditTarget`] of those
/// frames; `None` when the selection holds no area type, or holds other type too (the command refuses it).
pub(crate) fn shown_with_target(app: &VectorcraftApp) -> Option<(Shown, EditTarget)> {
    let st = app.session.active()?;
    let threaded = |id| st.doc.text_threads.iter().any(|t| t.len() > 1 && t.contains(&id));
    let mut frames = vec![];
    let mut ids = vec![];
    let mut other = false;
    for n in st.selection.objects.iter().filter_map(|id| st.doc.node(*id)) {
        n.walk(&mut |c| {
            let NodeKind::Text(t) = &c.kind else { return };
            if matches!(t.kind, TextKind::Area { .. }) {
                let (word, line) = t.area.block_gaps();
                frames.push((t.dynamic_text, word, line, threaded(c.id)));
                ids.push(c.id);
            } else {
                other = true;
            }
        });
    }
    let &(on, word, line, _) = frames.first().filter(|_| !other)?;
    ids.sort_unstable_by_key(|id| id.0);
    ids.dedup();
    let shown = Shown {
        on: frames.iter().all(|f| f.0 == on).then_some(on),
        word_gap: frames.iter().all(|f| f.1 == word).then_some(word),
        line_gap: frames.iter().all(|f| f.2 == line).then_some(line),
        enabled: frames.iter().all(|f| !f.3),
    };
    Some((shown, (st.uid, st.reverts, st.history_restores, st.rollbacks, ids)))
}

fn run(app: &mut VectorcraftApp, p: Value) {
    if let Err(e) = app.run("type.dynamicText", p) {
        app.status(e);
    }
}

/// Applies the edits of a gap field to the selected frames' `key` (`wordGap` or `lineGap`): the type shows each value of
/// a scrub or a wheel run as it comes, and the gesture is one undo step.
fn apply_gap(app: &mut VectorcraftApp, edit: &EditResponse<Option<f64>>, key: &str) {
    apply_number(app, edit, |app, gap, phase| live_run(app, "Dynamic Text", "type.dynamicText", json!({ key: gap }), phase));
}

/// What [`shown_with_target`] read.
pub(crate) type Reading = Option<(Shown, EditTarget)>;

/// The checkbox, and the gap rows while every selected frame has Block on, for `reading`, which
/// [`shown_with_target`] read from `app` as it is. Nothing shows without area type. Returns whether
/// anything was drawn.
pub(crate) fn rows(app: &mut VectorcraftApp, ui: &mut Ui, reading: Reading) -> bool {
    let Some((s, target)) = reading else { return false };
    let on = s.on.map_or(Mixed::Mixed, Mixed::Same);
    let out = Checkbox::new(Bind::given(on)).label(tl!("Dynamic Text")).enabled(s.enabled).show(ui);
    if let Some(&on) = out.events.committed() {
        run(app, json!({ "on": on }));
    }
    if s.on != Some(true) {
        return true;
    }
    let (lo, hi) = AreaOptions::WORD_GAP;
    Field::new(tl!("Word Gap")).show(ui, |ui, _| {
        let out = NumberField::new(tl!("Word Gap"), Bind::given(s.word_gap))
            .unit("%")
            .fixed_decimals(0)
            .range(lo..=hi)
            .step(10.0)
            .step_arrows(StepArrows::Leading)
            .edit_target(&target)
            .show(ui);
        apply_gap(app, &out.edit, "wordGap");
    });
    let (lo, hi) = AreaOptions::LINE_GAP;
    let lengths = crate::canvas::general_lengths(app);
    Field::new(tl!("Line Gap")).show(ui, |ui, _| {
        let out = NumberField::length(tl!("Line Gap"), Bind::given(s.line_gap), lengths).range(lo..=hi).edit_target(&target).show(ui);
        apply_gap(app, &out.edit, "lineGap");
    });
    true
}
