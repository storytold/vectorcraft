//! `plugin.toolEdit`: the objects a plug-in's tool returned for a gesture on the canvas
//! ([`vectorcraft_tools::plugin_tool`]), added to the document or changed in it.
//!
//! The tool has run the plug-in already: this command runs no plug-in code, so each preview of a
//! drag, the step kept at its end and a replay of it apply the same objects. They go through the
//! checks of a filter's output. Objects the tool leaves out stay as they are.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_plugins::gradients::GivenGradients;
use vectorcraft_plugins::objects;
use vectorcraft_plugins::permissions::Permission;
use vectorcraft_tools::plugin_tool::{COMMAND, editable_paths};

use super::{CommandSpec, EngineError, Result, Session, bad, cmd, create, has_doc, str_param};

/// What an error in the objects looks like to the user.
fn err(e: vectorcraft_plugins::Error) -> EngineError {
    EngineError::Other(e.to_string())
}

/// Gives the objects `ids` of `d` the current `look`.
fn take_look(d: &mut Document, ids: &[NodeId], look: &super::newart::NewArt) {
    for &id in ids {
        let Some(mut n) = d.node(id).cloned() else { continue };
        look.apply(d, &mut n);
        if let Some(slot) = d.node_mut(id) {
            *slot = n;
        }
    }
}

/// `plugin.toolEdit {id, objects, select?}`: adds the objects without an `id` (where new art goes in
/// the drawing mode in force, or beside the changed objects they are listed with, and with the
/// current fill and stroke when they give no paint of their own) and changes the ones with one, as
/// one undo step named after the plug-in → `{plugin, ids}`. Objects that change nothing make no undo step.
fn tool_edit(s: &mut Session, p: &Value) -> Result<Value> {
    let id = str_param(p, "id").ok_or_else(|| bad(COMMAND, "missing `id` (see plugin.list)"))?;
    let plugin = vectorcraft_plugins::tool::named(id).map_err(|e| bad(COMMAND, e.to_string()))?;
    let m = plugin.manifest();
    if !m.permissions().contains(&Permission::DocWrite) {
        return Err(bad(COMMAND, format!("`{}` wasn't granted `doc.write`", m.id)));
    }
    let Some(Value::Array(given)) = p.get("objects") else { return Err(bad(COMMAND, "`objects` must be a list of objects")) };
    if given.is_empty() {
        return Ok(json!({"plugin": m.id, "ids": []}));
    }
    let out = vectorcraft_plugins::tool::decode_objects(&json!({"objects": given})).map_err(|e| bad(COMMAND, e.to_string()))?;

    let st = s.doc()?;
    let changed: Vec<NodeId> = out.iter().filter_map(|o| o.id).collect();
    if !changed.is_empty() {
        let editable: HashSet<NodeId> = editable_paths(&st.doc, st.isolation).into_iter().collect();
        if let Some(id) = changed.iter().find(|id| !editable.contains(id)) {
            return Err(bad(COMMAND, format!("object {} isn't a path that can be edited (it may be locked, hidden or gone)", id.0)));
        }
    }
    let unpainted: Vec<bool> =
        out.iter().map(|o| o.id.is_none() && o.fills.is_none() && o.strokes.is_none() && o.effects.is_none() && o.opacity.is_none()).collect();
    let look = s.new_art_look(s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width);

    // New objects listed beside a changed one go beside it; on their own they go where new art goes.
    let on_their_own = changed.is_empty();
    let parent = if on_their_own { st.target_parent()? } else { None };
    let mode = if on_their_own { s.draw_mode } else { crate::DrawMode::Normal };
    let inside = s.draw_inside.filter(|t| mode == crate::DrawMode::Inside && st.doc.node(*t).is_some());
    let behind = (mode == crate::DrawMode::Behind).then(|| st.selection.in_paint_order(&st.doc).first().copied());
    let before = st.doc.clone();

    let mut d: Document = (*before).clone();
    let group = inside.map(|target| create::draw_inside_group(&mut d, target)).transpose()?;
    // A tool may copy the effects and the gradients of any object it can be given.
    let gradient = |p: &Paint| matches!(p, Paint::Gradient(_));
    let copies = |o: &objects::OutObject| {
        o.effects.is_some() || o.fills.iter().flatten().any(gradient) || o.strokes.iter().flatten().any(|s| gradient(&s.paint))
    };
    let given = if out.iter().any(copies) { editable_paths(&before, st.isolation) } else { vec![] };
    let gradients = GivenGradients::of_objects(given.iter().filter_map(|id| before.node(*id)));
    let art = super::plugin::MappedArt::from_art(given.iter().filter_map(|id| before.node(*id)));
    let textures = super::plugin::TextureBudget::new();
    let admit =
        |d: &Document, fx: &[vectorcraft_doc::Effect], n: &vectorcraft_doc::Node| super::plugin::admit_effects(COMMAND, &art, d, fx, n, &textures);
    let ids =
        objects::apply_output_given(&mut d, &changed, &gradients, out, group.or(parent), &admit).map_err(|e| textures.admission_error(e, err))?;
    let looked: Vec<NodeId> = ids.iter().zip(&unpainted).filter(|(_, u)| **u).map(|(id, _)| *id).collect();
    take_look(&mut d, &looked, &look);
    if let Some(below) = behind {
        let (container, at) = below.and_then(|b| before.position(b)).map_or((parent, 0), |(container, at, _)| (container, at));
        for (i, id) in ids.iter().enumerate() {
            d.move_node(*id, container, at + i)?;
        }
    }
    if !super::super::sanity::objects_in_range(&d, &ids) {
        return Err(EngineError::Other("result would exceed the canvas (coordinates out of range)".into()));
    }
    art.check_reshaped(Some((&*before, changed.as_slice())), &d, &ids)?;
    art.check_looks(&d, &looked)?;

    let made: Vec<NodeId> = ids.iter().copied().filter(|id| d.node(*id).is_some_and(objects::selectable)).collect();
    if super::plugin::same_art(&d.layers, &before.layers) {
        let mut sel = s.doc()?.selection.clone();
        sel.set_keeping_picks(made, &before, &before);
        if sel != s.doc()?.selection {
            s.select(|_, selection| *selection = sel)?;
        }
    } else {
        let label = vectorcraft_plugins::safe_mode::display_name(&m.name);
        drop::<Arc<Document>>(before);
        s.edit(&label, |doc, sel| {
            // The next gesture is given the picks again.
            sel.set_keeping_picks(made, doc, &d);
            *doc = d;
            Ok(())
        })?;
        if let (Some(target), Some(group)) = (inside, group) {
            create::isolate_draw_inside_group(s, target, group)?;
        }
    }
    Ok(json!({"plugin": m.id, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "plugin.toolEdit",
        "Edit with Plug-in Tool",
        [],
        None,
        "{id: an installed plug-in of kind \"tool\" with the permission doc.write (plugin.list), objects: [{…}] (what its tool returned, in the form of a filter's output: one with an `id` changes that path or compound path, one without is new), select?: bool = true (false keeps the prior selection)} apply the objects of a gesture with the plug-in's tool, as one undo step named after the plug-in; the tool sends this itself, so to use the tool choose it (tool.select \"plugin.<id>\") and make the gesture. Runs no plug-in code; objects it leaves out stay as they are, a locked, hidden or clipping path is refused, and a new object that gives no fills, strokes, effects or opacity takes the current fill and stroke. New objects go where new art goes in the drawing mode in force, and beside the changed objects they are listed with when there are any → {plugin, ids}",
        has_doc,
        tool_edit
    )]
}
