//! Effect menu commands (live effects) and Object → Expand Appearance.
//!
//! Effects are stored on the object's appearance (`appearance.effects`) and evaluated at render
//! time by `vectorcraft-effects` (re-exported by the renderer). The commands edit the objects'
//! own stacks, groups and layers included (layers through `ids`), or with `target: "contents"`
//! the objects inside them (see `appearance`).

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{FillRule, PathData};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::appearance::{MAX_ALIGNED, ON_ART, SharedStack, align_effects};
use vectorcraft_doc::pucker_bloat::{PUCKER_BLOAT, halve_params};
use vectorcraft_doc::random_transform::number;
use vectorcraft_doc::scribble::{SCRIBBLE, turn_params};
use vectorcraft_doc::{AppearanceItem, Document, Effect, Node, NodeKind, StrokeLayer, open_fills};
use vectorcraft_flatten::gradient_inks::noting_inks;
use vectorcraft_render::addons::halftone::uncut_strokes;
use vectorcraft_render::effects;

use super::appearance::{
    ItemTarget, aligned, aligned_effect_reference, appearance_roots, appearance_targets, design_reference, edit_targets, index_param, item_indices,
    item_target, item_target_at, reference_of, targets_contents, with_reference,
};
use super::expand::has_seeded;
use super::pathops::with_trim_param;
use super::rasterfx;
use super::textwrap_results::{WRAPS_DROPPED, append_warning, edit_reporting_peer_losses, fit_made_wraps, take_joinable_wrap, with_dropped};
use super::{CommandSpec, EngineError, NodeId, Result, Session, always, bad, check_switches, cmd, fileio, has_doc, str_param, switch_or};

/// The name of the `svg.filter` effect drawing `xml`: its `<filter>` id. An effect names the
/// document's filter of that name, so `xml` that differs from the document's filter of the same
/// name is refused.
fn svg_filter_name(s: &Session, xml: &str, cmd: &str) -> Result<String> {
    let name = effects::svg_filter::check(xml).map_err(|e| bad(cmd, e))?;
    if let Some(held) = s.doc()?.doc.svg_filters.iter().find(|f| f.name == name)
        && held.xml != xml.trim()
    {
        return Err(bad(
            cmd,
            format!("the document has another SVG filter named {name:?}: use svgFilter.apply, or svgFilter.define with `replace` to edit it"),
        ));
    }
    Ok(name)
}

/// The effect commands of the Effect menu and the Appearance panel, and the 3D and Materials
/// panel's Graphics.
pub fn specs() -> Vec<CommandSpec> {
    let mut specs = effect_specs();
    specs.extend(graphics::specs());
    specs
}

fn effect_specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "effect.apply",
            "Apply Effect",
            [],
            None,
            "{effect: id (see effect.list, e.g. \"stylize.dropShadow\", \"distort.roughen\", \"warp.arc\", or \"plugin.<id>\" for an installed effect plug-in), params?: {…} (missing keys take the dialog defaults; without onArt, an Outline Stroke, a Scribble or a Convert to Shape gets it as true as an effect of a whole path or compound path, and stays without it elsewhere), puckerBloatAmount?: \"full\" (A Pucker & Bloat always takes its amount in full when applied. It refuses values other than full or null. Action set files write this field.), item?: appearance item index|null (apply to that fill/stroke only; omitted: the Appearance panel's active item, else the whole object), ids?|id?: [..] (layers too), target?: \"object\"|\"contents\" (contents: the objects inside groups and layers), aligned?: bool (item is a row of the stack of the first of ids, else of the first selected object's reference stack (see docs/mcp.md for compound members and Contents edits): each other target gets the effect on its equal one, as the Appearance panel does for a mixed selection; with the art of a graph design in a series given first, a row of the art's stack: docs/mcp.md), savedBevel?: [[x, y]…] (with params bevel {custom: name}: the custom bevel's points, used in place of the bevels file's; the journal records them so a replay draws the same bevel after the file changes), defaultOnArt?: bool (default true: whether a new effect whose params leave onArt out gets it as above; the journal records it, and a saved step without it plays with it false, as does a call from a filter plug-in)} append a live effect to each selected object's appearance (a group's or layer's apply to its members as one piece: one combined shadow; a Pathfinder effect, which combines a group's contents, groups several loose selected objects first, in the same undo step); the art of a graph design in a graph series is left out, and objects that are all such art are an error (docs/mcp.md) → {ids (the object that item and index describe comes first), index, item, grouped?}",
            has_doc,
            apply
        ),
        cmd!(
            query "effect.list",
            "Effects",
            [],
            None,
            "{ids?|id?: object ids (default: the selection), target?: \"object\"|\"contents\"} → {catalog: [{id, label, menu, params, defaults, raster, lengths: {always, absolute (while relative is false)} (distance params Scale Strokes & Effects scales)}] (installed effect plug-ins last: id plugin.<plug-in id>, menu Effect › Plug-ins), applied: [{id, effects, items: [{index, kind: fill|stroke, effects}]}] (an effect has skipped: true while Safe Mode skips it: a plug-in effect, which the object keeps and draws without), activeItem} for the selection",
            always,
            list
        ),
        cmd!(
            "effect.remove",
            "Remove Effect",
            [],
            None,
            "{index: int (position in the effect list), indices?: [int] (several positions in the same list instead of index, removed in one undo step; every one must exist), item?: appearance item index|null (that fill/stroke's effects; omitted: the active item, else the object's), ids?|id?: [..], target?: \"object\"|\"contents\", aligned?: bool (index and item are rows of the stack of the first of ids, else of the first selected object's reference stack (see docs/mcp.md for compound members and Contents edits): each other target edits its equal one, as the Appearance panel does for a mixed selection; with the art of a graph design in a series given first, rows of the art's stack: docs/mcp.md)} → {ids}",
            has_doc,
            remove
        ),
        cmd!(
            "effect.setParams",
            "Effect Options",
            [],
            None,
            "{index: int, params?: {…} (merged into the current parameters; without a type, style or visibility setting, validated 3D values equal to their current values including defaults change nothing and add no undo step), warpStyle?: string (an existing Warp style suffix, e.g. arc or flag; changes only an applied Warp in place; params are checked against the new style), threeDType?: plane|extrude|revolve|inflate (the 3D and Materials panel's object type: changes only an applied 3D effect in place into Rotate, Extrude & Bevel, Revolve or Inflate; the settings the new effect also takes keep their values, rotation angles wrapped into -180..180 outside Revolve, and the others start at its defaults; params then merge into the new effect's; the type the effect already has, with nothing else given, changes nothing and records no undo step), scribbleAngle?: counterclockwise|clockwise (which way a Scribble's angle in params turns, counterclockwise by default; clockwise is for actions recorded when it did; any other word is refused, and the angles of other effects do not turn), puckerBloatAmount?: full|half (how much of a Pucker & Bloat's amount in params each anchor moves, full by default; half is for actions recorded when it moved half, and halves the amount; any other word is refused, and the amounts of other effects stay), visible?: bool (any other value but null is refused, when a step plays too), item?: appearance item index|null (as effect.remove), itemFallback?: bool (for a captured active row with aligned and named targets: use the same row index when no equal row exists), ids?|id?: [..], target?: \"object\"|\"contents\", aligned?: bool (index and item are rows of the stack of the first of ids, else of the first selected object's reference stack (see docs/mcp.md for compound members and Contents edits): each other target edits its equal effect or, for ordinary object effects, the same effect ID at the same index if it fits the stacking order; with the art of a graph design in a series given first, rows of the art's stack: docs/mcp.md), savedBevel?: [[x, y]…] (as effect.apply)} → {ids}",
            has_doc,
            set_params
        ),
        cmd!(
            "effect.lightingPreset",
            "3D Lighting Preset",
            [],
            None,
            "{index: int, preset: standard|diffuse|topLeft|right, item?: appearance item index|null (omitted: the active item, else the object's), ids?|id?: [..], target?: object|contents, aligned?: bool (index and item are rows of the stack of the first of ids, else of the first selected object's reference stack (see docs/mcp.md for compound members and Contents edits): each other target edits its equal one, as the Appearance panel does for a mixed selection; with the art of a graph design in a series given first, rows of the art's stack: docs/mcp.md)} replace an applied 3D effect's light rig and ambient with an original lighting preset; preserve shading, geometry and view; every target must resolve to a 3D effect (the one at index, or with aligned the one matching the reference's), otherwise nothing changes; that effect must be one other than Extrude & Bevel (Classic), Revolve (Classic) or Rotate (Classic), which have no lighting presets; one undo step → {ids}",
            has_doc,
            lighting_preset
        ),
        cmd!(
            "effect.expandAppearance",
            "Expand Appearance",
            ["Object"],
            None,
            "{ids?|id?: [..] (one that is hidden, locked or on a locked artboard is refused), target?, trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} turn each object's appearance into objects: every fill and stroke becomes an object of its own (a stroke stays a stroke, with its weight, dashes, arrowheads and width profile, on its own copy of the path, which object.expand or object.path.outlineStroke outline; brushed strokes become their brush art, or their outline if the brush is missing) grouped in paint order under the object's id and transparency (type, an image or a symbol instance hidden or locked in a selected group stays so, except that the region of clipping type can lose its lock; a locked path whose Transform effect makes copies stays locked as its art, with the copies inside it unlocked, and a locked path that becomes a group of its fills and strokes stays locked as that group, with the pieces inside it unlocked), geometry effects are baked. Transform copies of a path stay on one path when a later effect reshapes them together. Raster effects become an embedded image (shadows and outer glows below the art, or below each copy that a Transform effect makes with them, with members that knock each other out in a knockout group of their own above that image, except in a layer with sublayers or with a clipping path that paints and in a live group such as a graph or a Live Paint group, those of a path's, group's or layer's upper fill or stroke over the art it paints on; blur, feather and inner glow replace it; with the white background of the Document Raster Effects Settings, one image holds all raster effects of an object where the white of an image for each copy, fill or stroke would cover the object's paint; when a fill, a stroke or one of their shadows or outer glows has a blend mode, each fill and stroke of a path, compound path or type becomes an object or an image of its own that blends with the art behind it, unless one image has to hold them, as for a fill with both a Multiply shadow and a blur; an object with Rasterize as the only raster effect in its own list becomes an image made as object.rasterize makes it with the effect's options (in RGB where that command makes a CMYK image), with the raster effects of its fills and strokes in it, when the image is at most 64 million pixels and 32,768 pixels per side). If the copies of a live object carry raster effects, listed before the Transform effect that makes them, and use resources held only by a placed file, the object, its copies, and their raster effects become one image, in which a shadow's or glow's blend mode does not mix with the art behind the object. In the expanded art, type with effects or fills of its own is outlined; Crop Marks become a group of the object and its marks, which stands for the object's slice in the Object › Slice commands; Vector Halftone (addon.color.halftone) becomes a group of its dot paths, one per ink; a group's or layer's own fills and strokes become objects among its members, which are expanded too; the clipping path of a clip group or clipping layer expands to the region it clips to, with what it paints as art beside it (a plain path made a clipping path keeps its effects, and type that paints nothing and has only raster effects stays type), and one given on its own leaves the art it clips as it is; a symbol instance whose topmost fill or stroke is visible, has an opacity above 0 and has a geometry or raster effect becomes a group of its art, that fill's effects reshaping the art's filled shapes and that stroke's effects reshaping its stroked shapes, as the canvas draws them, its raster effects an image as for other objects; a symbol instance in that art whose topmost fill or stroke has such an effect (its own or one the outer instance passes on) becomes its art and image in turn. An outlined frame of threaded text leaves its thread with the text it shows, and a frame kept as type in a group stays in its thread. A dimension whose art it changes becomes a plain group of its art, except one selected with art it measures, directly or in groups without fills, strokes or effects of their own: its lines and label stay as they are, and if the new art no longer fits its link it stays where it was, no longer linked. Hidden fills, strokes and effects are dropped. A fill that Don't Fill Open Paths hides stays on a path that stays open and is left out where an effect closes the path; an object that draws nothing because of the setting stays as it is, with its fill and effects, when expanding would take the fill away. One expansion makes at most 1,024 images of raster effects, 256 megapixels in all (VectorCraft's own limits): an object or symbol instance whose image would go past them stays as it is, with its effects, and when nothing else expands that is an error. Raster effects check the strokes drawn by Distort Appearance envelopes, including visible blend steps that use strokes from hidden keys. The check skips an envelope or a container holding one when its own opacity is 0% and its parent is not a knockout group. Inside a visible envelope that the check reaches, it still evaluates paths at 0% opacity. Expand Appearance skips an object when a stroke it needs to outline is too complex, when the pattern nesting limit prevents a complete render, or when a geometry effect can't be applied in full: its result is too complex, a Transform effect can't make all its copies, the effects of one expansion would make more than 4,000,000 objects, its plug-in fails, is missing or is turned off, or a linked opacity mask can't take the effect. The object keeps its effects. When nothing else expands that is an error. The same goes for a group, symbol instance or live object whose Outline Stroke or plug-in effect reads its own strokes and fills in the faces of a 3D effect on an object around the one given, and for an object with something those faces leave out (a group's or layer's own fills and strokes, raster effects, color adjustments, Pathfinder effects, Crop Marks, Vector Bevel, Vector Halftone, a 3D effect of its own, the effects of a fill or stroke, the art of a brush, the different fills and strokes of type that would become outlines, and, unless the 3D effect is Rotate, a second fill or stroke that would become an object of its own with a solid of its own): expanding it would change the faces, so expand the object with the 3D effect instead. An object in a group or layer with a visible Pathfinder effect other than Trap, or with a visible Vector Bevel, stays too when its art would give that effect other shapes, or other fills and strokes where the result has those of the object: expand the group or layer instead. In Safe Mode, an object with a visible plug-in effect (in it, or in a symbol it places, a visible plain instance outside template layers in a group or layer whose raster effect makes an image of it included) is an error and nothing changes. Enabled when a selected or targeted object's appearance isn't basic (`ids` then pick which objects) → {ids, warning? (a stroke outline was too complex to trim; an image in the art couldn't be decoded, as object.rasterize says; a Rasterize image was made at the resolution of the drawing around it, as object.rasterize says; a contour gradient was drawn with its first color stop or at a lower resolution; white strokes stayed in the Vector Halftone dots because they could not be cut apart from the objects over them; one image holds fills, strokes, shadows or glows whose blend modes then don't reach the art behind the object; a blend in the resources that joined from a placed document stayed live and takes new random values for its Transform effects; raster effects were left past the limits; the new art lost text wrap options because wrapping text around it would take too much work; or Expand Appearance skipped objects because a stroke was too complex to outline, the pattern nesting limit prevented a complete render, a geometry effect could not be applied in full, the faces of a 3D effect around them would change or what a Pathfinder or Vector Bevel effect around them draws would change), warningDetails? (the same warnings as separate strings), rasterLeft? (how many objects were left because of the raster limits)}",
            can_expand,
            expand_appearance
        ),
        cmd!(
            "effect.duplicate",
            "Duplicate Effect",
            [],
            None,
            "{index: int, indices?: [int] (several positions in the same list instead of index; every one must exist), item?: appearance item index|null (as effect.remove), ids?|id?: [..], target?: \"object\"|\"contents\", aligned?: bool (index and item are rows of the stack of the first of ids, else of the first selected object's reference stack (see docs/mcp.md for compound members and Contents edits): each other target edits its equal one, as the Appearance panel does for a mixed selection; with the art of a graph design in a series given first, rows of the art's stack: docs/mcp.md)} insert a copy of each effect right after it, in one undo step → {ids}",
            has_doc,
            duplicate
        ),
        cmd!(
            "effect.move",
            "Move Effect",
            [],
            None,
            "{from: int|[int] (position in the source list; a list moves several effects of that list, which keep their order and land together), to: int (the position of the (first) moved effect in the destination list afterwards), fromItem?: appearance item index|null (the source list: that fill/stroke's effects, null the object's; omitted: the active item, else the object's), toItem?: item index|null (the destination list; default: the source list), copy?: bool (copy instead of move, as Alt-dragging the row), ids?|id?: [..], target?: \"object\"|\"contents\", aligned?: bool (different appearances allow only a reorder within the same shared fill or stroke, or within object effect lists that are identical or differ only in onArt; a graph design's art given first still requires equal appearances)} reorder an effect or move it between the object and its fills/strokes, as one undo step (an effect moved or copied to a fill or stroke loses its onArt) → {ids (the object that item and index describe comes first), index, item}",
            has_doc,
            move_effect
        ),
        cmd!(
            query "effect.deferredStatus",
            "Deferred Effects",
            [],
            None,
            "{} the live-effect plug-in stages the active document left undrawn: while a document is drawn on screen, the plug-in effects of its first view share a 2,000 ms budget (each run also keeps to its own 5,000 ms limit); a stage left out for want of time, or one that times out, fails or has no plug-in, draws its input art unchanged and stays listed until it gives a result (Effect › Refresh Deferred Effects, an edit to its input or parameters, or an export, which runs every stage under the per-call limit), or until its object is deleted or its effect is removed, moved or hidden (or its fill or stroke is hidden) → {budgetMs: 2000, effects: [{objectId (also an object in the art of a symbol, pattern, brush or opacity mask), effectIndex (in the object's effects, or in the fill's or stroke's), item? (the fill or stroke whose effect it is), pluginId, reason: budget|timeout|missing|failed|safeMode}]} (empty: none)",
            has_doc,
            deferred_status
        ),
        cmd!(
            "effect.refreshDeferred",
            "Refresh Deferred Effects",
            ["Effect"],
            None,
            "{ids?|id?: [object id] (objects of the document, also in the art of a symbol, pattern, brush or opacity mask; an object without a deferred stage adds nothing; an id of no object is an error; `id` names one; default: every object with a deferred stage)} run the deferred live-effect plug-in stages of those objects again (effect.deferredStatus), sharing a fresh 2,000 ms budget; a stage that gives a result is drawn with it; not an undo step. Enabled when a stage is deferred → {refreshed, stillDeferred (left out for want of time again, or not reached because the object, or a group or layer holding it, is hidden, or with a part of its input too small for the refresh's drawing), failed (timed out, failed or has no plug-in)}",
            has_deferred,
            refresh_deferred
        ),
    ]
}

/// The active document has deferred live-effect plug-in stages ([`deferred_status`]).
fn has_deferred(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if deferred_effects(&st.doc, &st.plugin_effects).is_empty() { Err("no plug-in effect is deferred".into()) } else { Ok(()) }
}

/// The objects the deferred stages of `fx` name, by id, each with whether it is in `d`'s layers.
/// An object that is not is looked for in the art `d` draws from elsewhere, where live-effect
/// plug-ins run too: the art of its symbols, patterns and brushes, and opacity masks.
fn stage_objects(d: &Document, fx: &vectorcraft_plugins::deferred::Deferrals) -> std::collections::HashMap<u64, (Arc<Node>, bool)> {
    let mut out = std::collections::HashMap::new();
    let mut rest = Vec::new();
    for object in fx.list().into_iter().map(|x| x.stage.object) {
        match d.node_arc(NodeId(object)) {
            Some(n) => {
                out.insert(object, (n.clone(), true));
            }
            None => rest.push(object),
        }
    }
    for (id, n) in definition_objects(d, &rest) {
        out.entry(id).or_insert((n, false));
    }
    out
}

/// The objects of `ids` found in the art `d` draws from outside its layers: the art of its
/// symbols, patterns and brushes, and opacity masks (in that art or in the layers).
fn definition_objects(d: &Document, ids: &[u64]) -> std::collections::HashMap<u64, Arc<Node>> {
    let mut out = std::collections::HashMap::new();
    if ids.is_empty() {
        return out;
    }
    let ids: std::collections::HashSet<u64> = ids.iter().copied().collect();
    let brushes = vectorcraft_brush::library(d);
    let symbols = d.symbols.iter().map(|s| &*s.art);
    let patterns = d.patterns.iter().flat_map(|p| p.art.iter().map(|a| &**a));
    let layers = d.layers.iter().map(|a| &**a);
    let mut look = |n: &Node| {
        if ids.contains(&n.id.0) {
            out.entry(n.id.0).or_insert_with(|| Arc::new(n.clone()));
        }
    };
    for a in symbols.chain(patterns).chain(brushes.iter().flat_map(|b| b.art())).chain(layers) {
        vectorcraft_doc::swatches::walk_with_masks(a, &mut look);
    }
    out
}

/// Is plug-in `plugin`'s effect at `stage`'s place in `n` (`None`: no such object), and visible,
/// on a visible fill or stroke when it is one's?
fn stage_holds(n: Option<&Node>, stage: vectorcraft_plugins::deferred::Stage, plugin: &str) -> bool {
    let Some(n) = n else { return false };
    let list = match stage.item {
        None => Some(n.appearance.effects.as_slice()),
        Some(i) => n.appearance.items.get(i).filter(|it| it.visible()).map(|it| it.effects().as_slice()),
    };
    list.and_then(|l| l.get(stage.effect)).is_some_and(|e| e.visible && e.id == vectorcraft_plugins::effect::effect_id(plugin))
}

/// Drops the records of `fx`'s stages whose object or plug-in effect is no longer at their place
/// in `d` ([`stage_holds`]), and gives the objects of the others ([`stage_objects`]).
fn prune(d: &Document, fx: &vectorcraft_plugins::deferred::Deferrals) -> std::collections::HashMap<u64, (Arc<Node>, bool)> {
    let objects = stage_objects(d, fx);
    fx.retain(|stage, plugin| stage_holds(objects.get(&stage.object).map(|(n, _)| &**n), stage, plugin));
    objects
}

/// The deferred stages of `d` as `effect.deferredStatus` lists them. The records of stages whose
/// object or plug-in effect is no longer at their place in `d` are dropped first.
fn deferred_effects(d: &Document, fx: &vectorcraft_plugins::deferred::Deferrals) -> Vec<Value> {
    prune(d, fx);
    fx.list()
        .into_iter()
        .map(|x| {
            let mut v = json!({"objectId": x.stage.object, "effectIndex": x.stage.effect, "pluginId": x.plugin, "reason": x.reason.name()});
            if let Some(i) = x.stage.item {
                v["item"] = json!(i);
            }
            v
        })
        .collect()
}

/// `effect.deferredStatus`.
fn deferred_status(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    Ok(json!({"budgetMs": vectorcraft_plugins::deferred::OPENING_BUDGET_MS, "effects": deferred_effects(&st.doc, &st.plugin_effects)}))
}

/// Draws `n` alone, small, as the canvas would (its live-effect plug-ins run inside the view that
/// applies): what matters is that it is drawn, not its pixels. Is every part of it drawn, none left
/// out for its size?
fn draw_small(renderer: &mut vectorcraft_render::Renderer, doc: &Document, n: &Arc<Node>) -> bool {
    let Some(b) = n.geometric_bounds() else { return false };
    let scale = 64.0 / b.width().max(b.height()).max(1.0);
    let view = craft_geom::Affine::scale(scale) * craft_geom::Affine::translate((1.0 - b.x0, 1.0 - b.y0));
    renderer.stats = Default::default();
    renderer.render_node(doc, n, 66, 66, view);
    renderer.stats.culled == 0
}

/// `effect.refreshDeferred`: each object of the document's layers is drawn again alone, small,
/// inside the document's view, so its stages are run with the input they were deferred with; a
/// hidden object, or one in a hidden layer or group, is not drawn. An object in the art of a
/// symbol, pattern, brush or opacity mask runs where that art is used: the visible layers are
/// drawn then. A stage input left out of a small drawing for its size stays deferred.
fn refresh_deferred(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let (doc, fx) = (st.doc.clone(), st.plugin_effects.clone());
    let ids = super::named_ids(p)?;
    let objects = prune(&doc, &fx);
    // An object of the art drawn outside the layers is valid whether or not it has a stage.
    let elsewhere: Vec<u64> = ids.iter().flatten().filter(|id| doc.node(**id).is_none() && !objects.contains_key(&id.0)).map(|id| id.0).collect();
    let found = definition_objects(&doc, &elsewhere);
    if let Some(id) = elsewhere.iter().find(|id| !found.contains_key(id)) {
        return Err(EngineError::NoNode(NodeId(*id)));
    }
    // Only the objects with a stage have anything to refresh.
    let ids: Option<Vec<u64>> = ids.map(|ids| {
        let mut ids: Vec<u64> = ids.iter().map(|id| id.0).filter(|id| objects.contains_key(id)).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    });
    let counts = fx.refresh(ids.as_deref(), |targets| {
        let mut renderer = vectorcraft_render::Renderer::new();
        let mut whole = Vec::new();
        fx.view(|| {
            let mut elsewhere = false;
            for id in targets {
                match objects.get(id) {
                    Some((n, true)) if doc.is_visible(NodeId(*id)) && draw_small(&mut renderer, &doc, n) => whole.push(*id),
                    Some((_, false)) => elsewhere = true,
                    _ => {}
                }
            }
            if elsewhere {
                for layer in doc.layers.iter().filter(|l| l.visible) {
                    draw_small(&mut renderer, &doc, layer);
                }
            }
        });
        whole
    });
    Ok(json!({"refreshed": counts.refreshed, "stillDeferred": counts.still_deferred, "failed": counts.failed}))
}

/// Report the first rendered 3D effect that keeps its shaded faces after an edit.
fn with_render_warning(s: &Session, ids: &[NodeId], mut out: Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let nodes = || ids.iter().filter_map(|id| d.node(*id));
    let within = effects::three_d_document(d, nodes().filter(|n| holds_solids(d, n)));
    let warning = |n: &Node| effects::rendered_warning(&within, n).or_else(|| effects::members_rendered_warning(&within, n));
    if let Some(message) = nodes().find_map(warning) {
        out["warning"] = json!(message);
    }
    Ok(out)
}

fn ids_json(ids: &[NodeId]) -> Value {
    json!(ids.iter().map(|i| i.0).collect::<Vec<_>>())
}

/// Put the object whose effect list the reply indexes first in its `ids`.
fn effect_reply(ids: &[NodeId], anchor: usize, item: Option<usize>, index: Option<usize>) -> Value {
    let mut ids: Vec<_> = ids.iter().map(|id| id.0).collect();
    ids.swap(0, anchor);
    json!({ "ids": ids, "index": index, "item": item })
}

/// An object's resolved effect position: the object, the appearance row (None for object
/// effects), and the position in that list.
type EffectTarget = (NodeId, Option<usize>, usize);

impl Session {
    /// Resolve the effect slots an effect dialog applies to or edits.
    pub fn effect_dialog_targets(&self, p: &Value, index: Option<usize>) -> Result<Vec<(NodeId, Option<usize>, usize)>> {
        let cmd = if index.is_some() { "effect.setParams" } else { "effect.apply" };
        effect_targets(self, p, item_target(self, p, cmd)?, index, cmd)
    }

    /// Can the effects of `node`, an object of the active document, those of its fill or stroke `item`
    /// when given, have `onArt` on?
    pub fn accepts_on_art(&self, node: &Node, item: Option<usize>) -> bool {
        self.active().is_some_and(|st| accepts_on_art(&st.doc, node, item))
    }

    /// Returns the `onArt` default (on) for a new effect without reading `onArt` or `defaultOnArt` in `p`.
    /// With `index`, returns the shared setting for the edited effects, with an absent option treated as off.
    /// Returns `None` if the targets can't be resolved, there are no targets, the option is unsupported,
    /// or the edited effects disagree.
    pub fn effect_on_art(&self, id: &str, p: &Value, index: Option<usize>) -> Option<bool> {
        if !effects::takes_on_art(id) {
            return None;
        }
        let targets = self.effect_dialog_targets(p, index).ok()?;
        let d = &self.doc().ok()?.doc;
        let mut shared = None;
        for (node, at, k) in targets {
            let n = d.node(node)?;
            let on = if index.is_some() {
                // An edit leaves a target with no effect at the index as it is.
                let Some(e) = n.appearance.effects_at(at).and_then(|fx| fx.get(k)) else { continue };
                if e.id != id {
                    return None;
                }
                effects::flag(&e.params, ON_ART, false)
            } else {
                true
            };
            if !accepts_on_art(d, n, at) || *shared.get_or_insert(on) != on {
                return None;
            }
        }
        shared
    }
}

pub(crate) fn effect_targets(s: &Session, p: &Value, item: ItemTarget, index: Option<usize>, cmd: &str) -> Result<Vec<EffectTarget>> {
    Ok(resolve_effect_targets(s, p, item, index.as_slice(), cmd, None)?
        .into_iter()
        .filter_map(|t| Some((t.id, t.item, *t.indices.first()?)))
        .collect())
}

struct EffectTargetList {
    id: NodeId,
    item: Option<usize>,
    indices: Vec<usize>,
}

/// Resolve each object's row and its effect alignment once. An empty request resolves the list
/// for appending. An explicit aligned row must match, while an active row may use the same index.
/// A multi-index edit passes the error to use if any index has no target.
fn resolve_effect_targets(
    s: &Session,
    p: &Value,
    item: ItemTarget,
    indices: &[usize],
    cmd: &str,
    missing: Option<&str>,
) -> Result<Vec<EffectTargetList>> {
    let mut roots = edit_targets(s, p, cmd)?;
    if missing.is_some() {
        let mut seen = HashSet::new();
        roots.retain(|id| seen.insert(*id));
    }
    let append = indices.is_empty();
    let of = if append { reference_of(s, p, &roots, item, cmd)? } else { aligned_effect_reference(s, p, &roots, item, cmd)? };
    let d = &s.doc()?.doc;
    let anchor = of.or_else(|| roots.get(item.effect_anchor(s, p, &roots)).copied()).and_then(|id| d.node(id));
    let anchor_level = anchor.map(|a| item.effect_anchor_item(&a.appearance, cmd)).transpose()?.flatten();
    let aligned = aligned(p, cmd)?;
    if aligned {
        for &index in indices {
            check_effect_index(anchor, anchor_level, index, cmd)?;
        }
    }
    let requested = if append { &[0][..] } else { indices };
    let mut covered = vec![false; requested.len()];
    let mut out = Vec::with_capacity(roots.len());
    let parameter_edit = matches!(cmd, "effect.setParams" | "effect.lightingPreset");
    let positional =
        if of.is_none() && parameter_edit && (anchor_level.is_none() || item.captured_active()) { indices.first().copied() } else { None };
    for (id, item) in roots.iter().zip(item.each_target_of(s, of, &roots)) {
        let (Some(item), Some(n)) = (item, d.node(*id)) else { continue };
        let at = item.effects_item(&n.appearance, cmd)?;
        let matches =
            anchor.filter(|f| aligned && !append && f.id != *id).and_then(|first| effect_index_mapping(first, anchor_level, n, at, positional));
        let mut first_match = None;
        let mut positions = Vec::new();
        for (pos, (&index, covered)) in requested.iter().zip(&mut covered).enumerate() {
            let mapped = matches.as_ref().map_or(Some(index), |map| map.get(index).copied().flatten());
            if let Some(index) = mapped {
                first_match.get_or_insert(pos);
                *covered = true;
                positions.push(index);
            }
        }
        if let Some(first) = first_match {
            out.push((first, EffectTargetList { id: *id, item: at, indices: positions }));
        }
    }
    if let Some(none) = missing
        && covered.contains(&false)
    {
        return Err(EngineError::Other(none.into()));
    }
    if cmd == "effect.lightingPreset" && out.len() != roots.len() {
        return Err(bad(cmd, "every target needs a matching 3D effect"));
    }
    // Preserve reply order: first by the requested effect each object matches, then by root order.
    out.sort_by_key(|(first, _)| *first);
    Ok(out.into_iter().map(|(_, target)| target).collect())
}

#[cfg(test)]
thread_local! {
    static EFFECT_LISTS_MATCHED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn effect_lists_matched() -> u64 {
    EFFECT_LISTS_MATCHED.get()
}

/// Match effects in stacking order within the resolved lists. None means the lists use the
/// same indices because the rows already match. An empty mapping shares no effects.
fn effect_index_mapping(
    first: &Node,
    first_at: Option<usize>,
    other: &Node,
    other_at: Option<usize>,
    positional: Option<usize>,
) -> Option<Vec<Option<usize>>> {
    match (first_at, other_at) {
        (Some(a), Some(b)) if first.appearance.items.get(a) == other.appearance.items.get(b) => return None,
        (Some(_), None) | (None, Some(_)) => return Some(vec![]),
        _ => {}
    }
    let (Some(first), Some(other)) = (first.appearance.effects_at(first_at), other.appearance.effects_at(other_at)) else {
        return Some(vec![]);
    };
    if first.len() > MAX_ALIGNED || other.len() > MAX_ALIGNED {
        return Some(vec![]);
    }
    #[cfg(test)]
    EFFECT_LISTS_MATCHED.set(EFFECT_LISTS_MATCHED.get() + 1);
    let mut matches = align_effects(first, other);
    // A same-index ID match for a parameter edit must fit between the exact matches.
    if let Some(index) = positional
        && first.get(index).zip(other.get(index)).is_some_and(|(a, b)| a.id == b.id)
        && let Some((before, [at, after @ ..])) = matches.split_at_mut_checked(index)
        && at.is_none()
        && before.iter().flatten().next_back().is_none_or(|&at| at < index)
        && after.iter().flatten().next().is_none_or(|&at| index < at)
    {
        *at = Some(index);
    }
    Some(matches)
}

fn check_effect_index(anchor: Option<&Node>, at: Option<usize>, index: usize, cmd: &str) -> Result<()> {
    if anchor.and_then(|n| n.appearance.effects_at(at)).is_none_or(|fx| index >= fx.len()) {
        return Err(bad(cmd, format!("no effect at index {index}")));
    }
    Ok(())
}

/// One undo step (`label`) adding the new effect `effect` last to the effect list `item` addresses
/// on each target (an appearance item's own effects, or the object's). With `on_art`, it has `onArt`
/// on where the target accepts it ([`accepts_on_art`]). Errors when there is no target. Returns the
/// changed ids.
fn add_effect(s: &mut Session, p: &Value, item: ItemTarget, cmd: &str, label: &str, effect: &Effect, on_art: bool) -> Result<Vec<NodeId>> {
    let targets = effect_targets(s, p, item, None, cmd)?;
    s.edit(label, |d, _| {
        let mut done = vec![];
        for &(id, at, _) in &targets {
            let on_art = on_art && d.node(id).is_some_and(|n| accepts_on_art(d, n, at));
            let Some(n) = d.node_mut(id) else { continue };
            let Some(fx) = n.appearance.effects_mut(at) else { continue };
            let mut effect = effect.clone();
            if on_art && let Some(params) = effect.params.as_object_mut() {
                params.insert(ON_ART.into(), true.into());
            }
            fx.push(effect);
            check_revolve_count(n, cmd)?;
            done.push(id);
        }
        if done.is_empty() {
            return Err(EngineError::Other("Apply Effect: select objects".into()));
        }
        Ok(done)
    })
}

/// One undo step (`label`) running `f` on the effect list of each target (an appearance item's own
/// effects, or the object's) with the target's index in it. Errors with `none` when `f` changed no
/// object. Returns the changed ids.
fn edit_effects_on(
    s: &mut Session,
    targets: &[EffectTarget],
    cmd: &str,
    label: &str,
    none: &str,
    mut f: impl FnMut(&mut Vec<Effect>, usize) -> bool,
) -> Result<Vec<NodeId>> {
    s.edit(label, |d, _| {
        let mut done = vec![];
        for &(id, at, index) in targets {
            let Some(n) = d.node_mut(id) else { continue };
            if n.appearance.effects_mut(at).is_some_and(|fx| f(fx, index)) {
                check_revolve_count(n, cmd)?;
                done.push(id);
            }
        }
        if done.is_empty() {
            return Err(EngineError::Other(none.into()));
        }
        Ok(done)
    })
}

/// [`edit_effects_on`] for several effects of one list (`indices`): `f` gets each target's list and
/// the positions of `indices` there, ascending; with `aligned`, a position a target doesn't share
/// is left out of it, and a target sharing none of them is left out. A position no target has is
/// an error with `none`, and nothing changes.
#[allow(clippy::too_many_arguments)]
fn edit_effects_at(
    s: &mut Session,
    p: &Value,
    item: ItemTarget,
    cmd: &str,
    label: &str,
    none: &str,
    indices: &[usize],
    mut f: impl FnMut(&mut Vec<Effect>, &[usize]) -> bool,
) -> Result<Vec<NodeId>> {
    // With a graph design's art given first, the indices are effects of its list: one it doesn't have names no effect,
    // and the edit is refused as a whole, as it is in a list that lacks one of them.
    let roots = appearance_targets(s, p)?;
    if let Some(of) = aligned_effect_reference(s, p, &roots, item, cmd)?
        && let Some(n) = s.doc()?.doc.node(of)
    {
        let ap = &n.appearance;
        let len = match item.effects_item(ap, cmd)? {
            None => ap.effects.len(),
            Some(i) => ap.items.get(i).map_or(0, |it| it.effects().len()),
        };
        if indices.iter().any(|i| *i >= len) {
            return Err(EngineError::Other(none.into()));
        }
    }
    let targets = resolve_effect_targets(s, p, item, indices, cmd, Some(none))?;
    s.edit(label, |d, _| {
        let mut done = vec![];
        for target in &targets {
            let Some(n) = d.node_mut(target.id) else { continue };
            if n.appearance.effects_mut(target.item).is_some_and(|fx| f(fx, &target.indices)) {
                check_revolve_count(n, cmd)?;
                done.push(target.id);
            }
        }
        if done.is_empty() {
            return Err(EngineError::Other(none.into()));
        }
        Ok(done)
    })
}

fn check_revolve_count(n: &Node, cmd: &str) -> Result<()> {
    let all = || n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects()));
    if all().filter(|e| e.id == effects::REVOLVE).count() > 1 {
        return Err(bad(cmd, "A profile supports one Revolve effect. Edit the existing effect's options instead."));
    }
    if all().filter(|e| effects::is_three_d(&e.id)).count() > 1 {
        return Err(bad(cmd, ONE_3D));
    }
    Ok(())
}

pub(crate) const ONE_3D: &str = "An object takes one 3D effect. Edit the existing effect's options, or remove it first.";

/// The Pathfinder Options that `effect.apply` gives a Pathfinder effect for the keys its `params`
/// leave out: the preferences' Pathfinder Options in force.
pub fn pathfinder_effect_options(s: &Session) -> effects::PathfinderEffectOptions {
    let current = super::pathops::current_pf_options(s);
    effects::PathfinderEffectOptions {
        precision: current.precision,
        remove_redundant_points: current.remove_redundant_points,
        remove_unpainted: current.remove_unpainted,
    }
}

/// The `effect.apply` parameter that says whether a new effect has `onArt` on when its `params` leave it out.
pub(super) const DEFAULT_ON_ART: &str = "defaultOnArt";

/// Gives the params `p` of a new step of `command`, made without running it, the `defaultOnArt` that the
/// journal records when the command runs.
pub fn set_new_effect_step_defaults(command: &str, p: &mut Value) {
    if matches!(command, "effect.apply" | "appearance.addEffect")
        && requested_effect(p).is_some_and(effects::takes_on_art)
        && p.get("params").and_then(|params| params.get(ON_ART)).is_none()
        && let Some(fields) = p.as_object_mut()
    {
        fields.entry(DEFAULT_ON_ART).or_insert(Value::Bool(true));
    }
}

const ON_ART_TARGET: &str = "`onArt` requires an effect on a whole path or compound path (`item: null`, excluding guides and clipping paths)";

/// Can the effects of `node` in `d`, those of its fill or stroke `item` when given, have `onArt` on
/// ([`Node::accepts_on_art`], [`ON_ART_TARGET`])? A compound clipping path read from a file has no
/// mark: its clip names it.
fn accepts_on_art(d: &Document, node: &Node, item: Option<usize>) -> bool {
    let clips = || {
        let parent = d.parent_of(node.id).and_then(|parent| d.node(parent));
        parent.and_then(Node::clipping_path).is_some_and(|path| path.id == node.id)
    };
    node.accepts_on_art(item) && !clips()
}

/// Does new effect `id` with `params` have `onArt` on in each list that accepts it
/// ([`accepts_on_art`])? It does when `params` leaves the option out and `p`'s `defaultOnArt` is
/// on, as it is unless given. The journal entry records `defaultOnArt`, and a saved step without it has it
/// off, so a step from before new effects had `onArt` on draws as it did. A command that a filter plug-in
/// calls records nothing, so it has it off too, live and in a replay.
fn new_on_art(s: &mut Session, p: &Value, id: &str, params: &Value, cmd: &str) -> Result<bool> {
    let on = switch_or(p, DEFAULT_ON_ART, s.notes_preferences(), cmd)?;
    if !effects::takes_on_art(id) || params.get(ON_ART).is_some() {
        return Ok(false);
    }
    s.note_journal(DEFAULT_ON_ART, on.into());
    Ok(on)
}

/// Refuses `onArt: true` in the `params` given for new effect `id` when one of the targets `per`, each
/// with the list the effect goes to, doesn't accept it ([`accepts_on_art`]).
fn check_given_on_art(s: &Session, id: &str, params: &Value, per: &[(NodeId, Option<ItemTarget>)], cmd: &str) -> Result<()> {
    if !effects::takes_on_art(id) || params.get(ON_ART) != Some(&Value::Bool(true)) {
        return Ok(());
    }
    let d = &s.doc()?.doc;
    for &(target, at) in per {
        let Some(at) = at else { continue };
        let n = d.node(target).ok_or(EngineError::NoNode(target))?;
        if !accepts_on_art(d, n, at.effects_item(&n.appearance, cmd)?) {
            return Err(bad(cmd, ON_ART_TARGET));
        }
    }
    Ok(())
}

/// Takes `onArt` off effect `e`, when it reads it: `e` goes to a list that can't have it on.
fn leave_art(e: &mut Effect) {
    if effects::takes_on_art(&e.id)
        && let Some(params) = e.params.as_object_mut()
    {
        params.remove(ON_ART);
    }
}

/// The effect an apply request names, including the older `id` parameter.
pub(crate) fn requested_effect(p: &Value) -> Option<&str> {
    str_param(p, "effect").or_else(|| str_param(p, "id"))
}

/// Validate an effect's `params` object using the same checks `effect.apply` enforces.
/// Exposed for Action Studio's in-place **Effect Settings…** dialog confirmation.
pub fn validate_effect_params(cmd: &str, id: &str, params: &Value) -> Result<()> {
    super::params::check_effect_color(cmd, id, params)?;
    super::params::check_effect_channel(cmd, id, params)?;
    super::params::check_effect_center(cmd, id, params)?;
    super::params::check_effect_halftone_style(cmd, id, params)?;
    super::params::check_effect_halftone_screening(cmd, id, params)?;
    super::params::check_effect_halftone_inks(cmd, id, params)?;
    super::params::check_effect_vector_bevel(cmd, id, params)?;
    super::params::check_effect_pathfinder(cmd, id, params)?;
    Ok(())
}

/// `effect.apply`: adds effect `effect` (or `id`) with `params`, its defaults filled in, to the
/// targets' active item as one undo step; the legacy `id` form defaults to the object itself.
/// A 3D effect must fit each target, which takes only one.
/// A Pathfinder effect on loose objects groups them first. → `{ids, index, item}`.
pub(crate) fn apply(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "effect.apply";
    let id = requested_effect(p).ok_or_else(|| bad(C, "missing `effect` id"))?;
    // An effect given as `id` names no objects: the targets are read with that `id` left out.
    // The legacy alias has always applied to each path, even when the selection is loose.
    let legacy_alias = str_param(p, "effect").is_none();
    let effect_as_id;
    let p = if legacy_alias {
        let mut q = p.clone();
        if let Some(o) = q.as_object_mut() {
            // Removing the effect alias must not make the active appearance row the default.
            o.entry("item").or_insert(Value::Null);
            o.remove("id");
        }
        effect_as_id = q;
        &effect_as_id
    } else {
        p
    };
    let mut params = p.get("params").cloned().unwrap_or(Value::Null);
    if !params.is_null() && !params.is_object() {
        return Err(bad(C, "`params` must be an object"));
    }
    validate_effect_params(C, id, &params)?;
    let on_art = new_on_art(s, p, id, &params, C)?;
    // Crop Marks take their style from the preferences when applied.
    if id == effects::CROP_MARKS && params.get("style").is_none() {
        params["style"] = json!(s.crop_mark_style().id());
    }
    // A Pathfinder effect keeps the Pathfinder Options in force when it is applied, those `params`
    // give aside. They join the journal entry, so replaying it gives the same effect.
    if effects::takes_pathfinder_options(id) {
        if let Value::Object(filled) = pathfinder_effect_options(s).to_params() {
            for (key, v) in filled {
                if params.get(&key).is_none() {
                    params[key.as_str()] = v;
                }
            }
        }
        s.note_journal("params", params.clone());
    }
    if texture_load_effect(id) {
        load_texture(&mut params, C)?;
    }
    // A custom bevel by name takes a copy of its points from the bevels file.
    if bevel_effect(id) {
        super::bevels::resolve_custom(s, p, &mut params, C)?;
    }
    // An SVG filter needs its <filter> element, and is named by its id.
    if id == effects::SVG_FILTER {
        let xml = params.get("xml").and_then(Value::as_str).ok_or_else(|| bad(C, "give `xml`, one SVG <filter> element"))?;
        params["name"] = json!(svg_filter_name(s, xml, C)?);
    }
    let effect = effects::new_effect(id, &params).ok_or_else(|| bad(C, format!("unknown effect `{id}`")))?;
    let label = effects::effect_info(id).map(|e| e.label.trim_end_matches('…').to_string()).unwrap_or_default();
    aligned(p, C)?;
    if let Some(loose) = if legacy_alias { None } else { loose_for_pathfinder(s, p, id)? } {
        let gid = s.edit_effect(id, |s| {
            s.edit(&label, |d, sel| {
                super::intertwine::check_joining(d, &loose, C)?;
                let gid = super::object::group_operands(d, &loose)?;
                d.node_mut(gid).ok_or(EngineError::NoNode(gid))?.appearance.effects.push(effect.clone());
                sel.set([gid]);
                Ok(gid)
            })
        })?;
        return Ok(json!({ "ids": [gid.0], "index": 0, "item": null, "grouped": true }));
    }
    let item = item_target(s, p, C)?;
    // The item as each target has it, read before the effect changes their rows: a row of a graph design's art, which is
    // left out of the targets, is the row equal to it there, and a target without one is left out.
    let targets = edit_targets(s, p, C)?;
    let of = aligned_effect_reference(s, p, &targets, item, C)?;
    let per: Vec<(NodeId, Option<ItemTarget>)> = targets.iter().copied().zip(item.per_target_of(s, of, &targets)).collect();
    check_given_on_art(s, id, &params, &per, C)?;
    if effects::is_three_d(id) {
        let d = &s.doc()?.doc;
        let within = effects::three_d_document(d, per.iter().filter(|(_, at)| at.is_some()).filter_map(|(target, _)| d.node(*target)));
        for &(target, at) in &per {
            let Some(at) = at else { continue };
            let n = d.node(target).ok_or(EngineError::NoNode(target))?;
            // A new effect goes after the item's (or the object's) others.
            let on = at.effects_item(&n.appearance, C).ok().flatten();
            let on = on.and_then(|i| Some((Some(i), n.appearance.items.get(i)?.effects().len())));
            let on = on.unwrap_or((None, n.appearance.effects.len()));
            effects::validate_three_d_at_in(Some(&within), n, id, &effect.params, on).map_err(|e| bad(C, e))?;
            if let Some(name) = effects::missing_symbol(d, &effect.params, None) {
                return Err(bad(C, format!("no symbol named `{name}`")));
            }
            if id == effects::REVOLVE && effects::has_revolve(n) {
                return Err(bad(C, "A profile supports one Revolve effect. Edit the existing effect's options instead."));
            }
            if effects::has_revolve(n) || effects::has_solid(n) {
                return Err(bad(C, ONE_3D));
            }
        }
    }
    let ids = s.edit_effect(id, |s| add_effect(s, p, item, C, &label, &effect, on_art))?;
    // The item the effect landed on in the object whose row the item is (the first selected object
    // for the active item, which applies where it fits), and the effect's index in that object, as a
    // later aligned command reads it.
    let k = item.effect_anchor(s, p, &ids);
    let first = ids.get(k).and_then(|id| s.doc().ok()?.doc.node(*id));
    let at = match of {
        Some(_) => ids.get(k).and_then(|id| per.iter().find(|(t, _)| t == id)).and_then(|(_, at)| *at).unwrap_or(item),
        None => item,
    };
    let landed = first.and_then(|n| at.effects_item(&n.appearance, C).ok().flatten());
    let index = first.and_then(|n| n.appearance.effects_at(landed)).map_or(0, |fx| fx.len().saturating_sub(1));
    with_render_warning(s, &ids, effect_reply(&ids, k, landed, Some(index)))
}

/// The selected objects a Pathfinder effect should group before it applies: it combines the
/// contents of a group or layer, so on several loose objects (none a group) it would do nothing.
/// `None` when the effect isn't one, objects are named (`ids`) or another target is asked for.
fn loose_for_pathfinder(s: &Session, p: &Value, id: &str) -> Result<Option<Vec<NodeId>>> {
    if !effects::is_pathfinder(id) || ["ids", "id", "item", "target"].iter().any(|k| p.get(k).is_some()) {
        return Ok(None);
    }
    let d = &s.doc()?.doc;
    // The art of a graph design in a series stays where the graph draws it.
    let roots = super::appearance::without_design_art(d, super::appearance::appearance_targets(s, p)?, "effect.apply")?;
    let grouped = roots.iter().any(|r| d.node(*r).is_some_and(|n| matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. })));
    Ok((roots.len() >= 2 && !grouped).then_some(roots))
}

/// `effect.list`: the effect catalog (built-in and plug-in effects) and the effects applied to the selection, with the active item.
fn list(s: &mut Session, p: &Value) -> Result<Value> {
    let catalog: Vec<Value> = effects::effect_catalog()
        .into_iter()
        .chain(effects::plugin_effects())
        .map(|e| {
            json!({"id": e.id, "label": e.label, "menu": e.menu, "params": e.params, "defaults": e.defaults, "raster": e.raster,
            "lengths": {"always": e.lengths.always, "absolute": e.lengths.absolute}})
        })
        .collect();
    let mut applied = vec![];
    if s.active().is_some() {
        // A plug-in effect Safe Mode skips says so (`skipped`): the object keeps it.
        let fx = |e: &[Effect]| {
            Value::Array(
                e.iter()
                    .map(|e| {
                        let mut v = serde_json::to_value(e).unwrap_or(Value::Null);
                        if vectorcraft_plugins::effect::skipped(&e.id)
                            && let Some(o) = v.as_object_mut()
                        {
                            o.insert("skipped".into(), json!(true));
                        }
                        v
                    })
                    .collect(),
            )
        };
        for id in appearance_targets(s, p)? {
            if let Some(n) = s.doc()?.doc.node(id) {
                let items: Vec<Value> = n
                    .appearance
                    .items
                    .iter()
                    .enumerate()
                    .map(|(i, it)| json!({"index": i, "kind": it.kind_name(), "effects": fx(it.effects())}))
                    .collect();
                applied.push(json!({"id": id.0, "effects": fx(&n.appearance.effects), "items": items}));
            }
        }
    }
    Ok(json!({ "catalog": catalog, "applied": applied, "activeItem": s.appearance_item() }))
}

/// The effects `effect.remove` / `effect.duplicate` act on: `indices`, else `index` (ascending, no
/// repeats), and the "no effect" message naming them.
fn effect_indices(p: &Value, cmd: &str) -> Result<(Vec<usize>, String)> {
    let idx = item_indices(p, cmd)?;
    let list = idx.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
    let none = if idx.len() == 1 { format!("{cmd}: no effect at index {list}") } else { format!("{cmd}: no effects at indices {list}") };
    Ok((idx, none))
}

/// `effect.remove`: removes effect `index`, or every one of `indices`, from the object's list or fill/stroke `item`'s, in one undo step.
fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "effect.remove";
    let (idx, none) = effect_indices(p, C)?;
    let item = item_target(s, p, C)?;
    let label = if idx.len() == 1 { "Remove Effect" } else { "Remove Effects" };
    let ids = edit_effects_at(s, p, item, C, label, &none, &idx, |fx, idx| {
        // Every effect must exist; from the top down, so the lower positions stay valid.
        if idx.iter().any(|i| *i >= fx.len()) {
            return false;
        }
        for &i in idx.iter().rev() {
            fx.remove(i);
        }
        true
    })?;
    Ok(json!({ "ids": ids_json(&ids) }))
}

/// `effect.duplicate`: copies effect `index`, or each of `indices`, right after its original, in one undo step.
fn duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "effect.duplicate";
    let (idx, none) = effect_indices(p, C)?;
    let item = item_target(s, p, C)?;
    let label = if idx.len() == 1 { "Duplicate Effect" } else { "Duplicate Effects" };
    let ids = edit_effects_at(s, p, item, C, label, &none, &idx, |fx, idx| {
        if idx.iter().any(|i| *i >= fx.len()) {
            return false;
        }
        // From the top down, so each copy goes right after its original.
        for &i in idx.iter().rev() {
            if let Some(e) = fx.get(i).cloned() {
                fx.insert(i + 1, e);
            }
        }
        true
    })?;
    Ok(json!({ "ids": ids_json(&ids) }))
}

impl Session {
    /// Can the Appearance panel reorder shared effects on the exact subjects it displays?
    /// A generated graph design or a selection normalized to different objects has no matching row.
    pub fn can_reorder_selected_effects(&self) -> bool {
        let Ok(st) = self.doc() else { return false };
        let Ok(roots) = edit_targets(self, &Value::Null, "effect.move") else { return false };
        let selected: HashSet<_> = self.appearance_selection().map(|node| node.id).collect();
        roots.len() == selected.len() && roots.iter().all(|id| selected.contains(id) && st.doc.is_editable(*id))
    }
}

/// Resolves a same-list reorder for objects whose appearances differ. Every object must share the
/// complete ordered object effect list or the same fill/stroke row, with its effects, before editing.
fn shared_reorder_slots(d: &Document, ids: &[NodeId], source: ItemTarget, anchor: usize) -> Option<Vec<Option<usize>>> {
    let mut seen = HashSet::with_capacity(ids.len());
    let mut appearances: Vec<&vectorcraft_doc::Appearance> =
        ids.iter().map(|id| d.node(*id).filter(|_| seen.insert(*id) && d.is_editable(*id)).map(|n| &*n.appearance)).collect::<Option<_>>()?;
    let first = *appearances.get(anchor)?;
    if source == ItemTarget::Top {
        return appearances.iter().all(|ap| ap.same_effect_rows(first)).then(|| vec![None; appearances.len()]);
    }
    let item = source.effects_item(first, "effect.move").ok()??;
    appearances.swap(0, anchor);
    let shared = SharedStack::of(&appearances);
    let mut slots = (0..appearances.len()).map(|k| shared.item_in(item, k).map(Some)).collect::<Option<Vec<_>>>()?;
    slots.swap(0, anchor);
    Some(slots)
}

/// `effect.move`: moves (with `copy`: copies) effect `from`, or the effects `from` lists as one block in their order, to `to` in its own list or in `toItem`'s.
fn move_effect(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "effect.move";
    // One position or several (ascending, no repeats).
    let from = match p.get("from") {
        Some(Value::Array(_)) => {
            let list = json!({ "indices": p["from"] });
            item_indices(&list, C)?
        }
        _ => vec![index_param(p, "from", C)?],
    };
    let to = index_param(p, "to", C)?;
    let src = item_target_at(s, p, "fromItem", C)?;
    let dst = if p.get("toItem").is_some() { item_target_at(s, p, "toItem", C)? } else { src };
    let copy = switch_or(p, "copy", false, C)?;
    let roots = edit_targets(s, p, C)?;
    let reference = design_reference(s, p, &roots, C)?;
    let d = &s.doc()?.doc;
    let aligned = aligned(p, C)?;
    if aligned {
        let anchor = reference.or_else(|| roots.get(src.effect_anchor(s, p, &roots)).copied()).and_then(|id| d.node(id));
        let at = anchor.map(|n| src.effects_item(&n.appearance, C)).transpose()?.flatten();
        for &index in &from {
            check_effect_index(anchor, at, index, C)?;
        }
    }
    let slots = if aligned && super::appearance::appearances_differ(d, &with_reference(reference, &roots)) {
        // The source and the destination must name the same row in every object, whether given or the active one.
        let shared = (!copy && reference.is_none())
            .then(|| {
                shared_reorder_slots(d, &roots, src, src.anchor(s, &roots))
                    .filter(|source| src == dst || shared_reorder_slots(d, &roots, dst, dst.anchor(s, &roots)).as_ref() == Some(source))
            })
            .flatten();
        Some(shared.ok_or_else(|| bad(C, "effects of objects whose appearances differ can't be moved together"))?)
    } else {
        None
    };
    // Where the effect landed in each object it moved in, in the order of `ids`.
    let mut landed = vec![];
    let ids = s.edit(if copy { "Duplicate Effect" } else { "Move Effect" }, |d, _| {
        let mut done = vec![];
        for (k, id) in roots.iter().enumerate() {
            let Some(n) = d.node(*id) else { continue };
            let (si, di) = match &slots {
                Some(slots) => (slots[k], slots[k]),
                None => (src.effects_item(&n.appearance, C)?, dst.effects_item(&n.appearance, C)?),
            };
            let keeps_on_art = si == di || accepts_on_art(d, n, di);
            let Some(n) = d.node_mut(*id) else { continue };
            let Some(fx) = n.appearance.effects_mut(si).filter(|fx| from.iter().all(|i| *i < fx.len())) else { continue };
            // Taken out from the top down, so the lower positions stay valid; put back in order.
            let mut taken: Vec<Effect> = from.iter().rev().filter_map(|&i| if copy { fx.get(i).cloned() } else { Some(fx.remove(i)) }).collect();
            taken.reverse();
            if !keeps_on_art {
                taken.iter_mut().for_each(leave_art);
            }
            let Some(fx) = n.appearance.effects_mut(di) else { continue };
            let at = to.min(fx.len());
            fx.splice(at..at, taken);
            check_revolve_count(n, C)?;
            landed.push((at, di));
            done.push(*id);
        }
        if done.is_empty() {
            let list = from.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
            return Err(EngineError::Other(format!("{C}: no effect at index {list}")));
        }
        Ok(done)
    })?;
    // The reply names the object whose row the destination is, as `effect.apply` does: the first
    // selected object for the active item and for an aligned edit of the selection (which need not
    // paint first), else the first target.
    let anchor = dst.effect_anchor(s, p, &ids);
    let (index, item) = landed.get(anchor).copied().unzip();
    Ok(effect_reply(&ids, anchor, item.flatten(), index))
}

/// The ids of the effects `effect.setParams` with `p` edits, for the check of their parameters
/// (none when `p` doesn't say which: running it reports why).
pub(crate) fn set_params_effects(s: &Session, p: &Value) -> Vec<String> {
    const C: &str = "effect.setParams";
    let (Ok(index), Ok(item), Ok(st)) = (index_param(p, "index", C), item_target(s, p, C), s.doc()) else {
        return vec![];
    };
    let Ok(targets) = effect_targets(s, p, item, Some(index), C) else { return vec![] };
    // A 3D effect whose type `threeDType` changes, and a Warp whose style `warpStyle` changes, take
    // the new effect's parameters.
    let kind = three_d_type(p, C).ok().flatten();
    let warp = p.get("warpStyle").and_then(Value::as_str).filter(|style| effects::WarpStyle::from_id(style).is_some());
    edited_effect_ids(&st.doc, &targets, kind, warp)
}

fn edited_effect_ids(d: &vectorcraft_doc::Document, targets: &[EffectTarget], kind: Option<&str>, warp: Option<&str>) -> Vec<String> {
    let effect = |&(id, at, index): &(NodeId, Option<usize>, usize)| {
        let id = &d.node(id)?.appearance.effects_at(at)?.get(index)?.id;
        Some(edited_effect_id(id, kind, warp))
    };
    targets.iter().filter_map(effect).collect()
}

/// The id effect `id` has once `effect.setParams` sets its 3D type to `kind` or its Warp style to
/// `warp` (each when given and when `id` is an effect of that family).
fn edited_effect_id(id: &str, kind: Option<&str>, warp: Option<&str>) -> String {
    let is_warp = id.strip_prefix("warp.").and_then(effects::WarpStyle::from_id).is_some();
    match (kind, warp) {
        (Some(to), _) if effects::is_three_d(id) => to.to_string(),
        (_, Some(style)) if is_warp => format!("warp.{style}"),
        _ => id.to_string(),
    }
}

/// The effect `threeDType` in `p` turns a 3D effect into ([`effects::THREE_D_TYPES`]), when given.
fn three_d_type(p: &Value, cmd: &str) -> Result<Option<&'static str>> {
    let key = "threeDType";
    let Some(v) = p.get(key) else { return Ok(None) };
    match v.as_str().and_then(|t| effects::THREE_D_TYPES.iter().find(|(name, _)| *name == t)) {
        Some((_, id)) => Ok(Some(id)),
        None => {
            let names: Vec<&str> = effects::THREE_D_TYPES.iter().map(|(name, _)| *name).collect();
            Err(bad(cmd, format!("`{key}` must be one of {}", names.join(", "))))
        }
    }
}

fn lighting_preset(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "effect.lightingPreset";
    let patch = str_param(p, "preset")
        .and_then(effects::lighting_preset_params)
        .ok_or_else(|| bad(C, "preset must be standard, diffuse, topLeft or right"))?;
    let index = index_param(p, "index", C)?;
    let item = item_target(s, p, C)?;
    // Validate every resolved target before changing any object's lighting rig.
    let targets = effect_targets(s, p, item, Some(index), C)?;
    for &(id, slot, index) in &targets {
        let n = s.doc()?.doc.node(id).ok_or(EngineError::NoNode(id))?;
        let effect = n.appearance.effects_at(slot).and_then(|fx| fx.get(index));
        if !effect.is_some_and(|e| effects::is_three_d(&e.id)) {
            return Err(bad(C, format!("object {} needs a 3D effect at index {index}", id.0)));
        }
        // The classic 3D effects have no lighting presets; their lights are set in their own options.
        if let Some(e) = effect.filter(|e| effects::is_classic_three_d(&e.id)) {
            let name = effects::effect_info(&e.id).map_or("This effect", |info| info.label.trim_end_matches('…'));
            return Err(bad(C, format!("object {}: {name} at index {index} has no lighting presets; set its lights with effect.setParams", id.0)));
        }
    }
    let mut options = p.clone();
    let map = options.as_object_mut().ok_or_else(|| bad(C, "parameters must be an object"))?;
    map.remove("preset");
    map.insert("params".into(), patch);
    set_params_on(s, &options, index, &targets)
}

/// `effect.setParams`: merges `params` into the effect at `index` of the targets' active item, and
/// sets its Warp style (`warpStyle`), its 3D type (`threeDType`) or visibility (`visible`), as one
/// undo step. They are checked as `effect.apply` checks them, and a visible 3D effect must still
/// fit; a hidden one has its given values checked. → `{ids}`.
pub(crate) fn set_params(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "effect.setParams";
    let index = index_param(p, "index", C)?;
    let item = item_target(s, p, C)?;
    let targets = effect_targets(s, p, item, Some(index), C)?;
    set_params_on(s, p, index, &targets)
}

/// The params of an `effect.setParams` for the effects whose values the step gives as earlier versions
/// counted them. Which effect a step changes is known only when it runs.
struct EarlierValues {
    /// What a Scribble takes when `scribbleAngle` says that the angle is clockwise.
    scribble: Option<Value>,
    /// What a Pucker & Bloat takes when `puckerBloatAmount` says that an anchor moves half the amount.
    pucker_bloat: Option<Value>,
}

impl EarlierValues {
    /// Those in `params`, by the words beside them in `p`. A null angle, which a saved step may give,
    /// draws as the default angle did.
    fn of(p: &Value, params: &Value, cmd: &str) -> Result<Self> {
        let converted = |earlier: bool, key: &str, convert: fn(&mut Value)| {
            (earlier && params.get(key).is_some()).then(|| {
                let mut params = params.clone();
                convert(&mut params);
                params
            })
        };
        Ok(Self {
            scribble: converted(super::params::scribble_angle_is_clockwise(cmd, p)?, "angle", turn_params),
            pucker_bloat: converted(super::params::pucker_bloat_amount_is_half(cmd, p)?, "amount", halve_params),
        })
    }

    /// The params that effect `id` takes in place of the step's own.
    fn given(&self, id: &str) -> Option<&Value> {
        match id {
            SCRIBBLE => self.scribble.as_ref(),
            PUCKER_BLOAT => self.pucker_bloat.as_ref(),
            _ => None,
        }
    }
}

fn set_params_on(s: &mut Session, p: &Value, index: usize, targets: &[EffectTarget]) -> Result<Value> {
    const C: &str = "effect.setParams";
    let mut params = p.get("params").cloned().unwrap_or(Value::Null);
    if !params.is_null() && !params.is_object() {
        return Err(bad(C, "`params` must be an object"));
    }
    let kind = three_d_type(p, C)?;
    let warp_id = p
        .get("warpStyle")
        .map(|v| -> Result<String> {
            let style = v.as_str().filter(|style| effects::WarpStyle::from_id(style).is_some()).ok_or_else(|| bad(C, "unknown Warp style"))?;
            Ok(format!("warp.{style}"))
        })
        .transpose()?;
    let earlier = EarlierValues::of(p, &params, C)?;
    check_switches(p, &["visible"], C)?;
    let visible = p.get("visible").and_then(Value::as_bool);
    let warp_style = p.get("warpStyle").and_then(Value::as_str);
    let edited = edited_effect_ids(&s.doc()?.doc, targets, kind, warp_style);
    for effect in &edited {
        super::params::check_effect_color(C, effect, &params)?;
        super::params::check_effect_channel(C, effect, &params)?;
        super::params::check_effect_center(C, effect, &params)?;
        super::params::check_effect_halftone_style(C, effect, &params)?;
        super::params::check_effect_halftone_screening(C, effect, &params)?;
        super::params::check_effect_halftone_inks(C, effect, &params)?;
        super::params::check_effect_vector_bevel(C, effect, &params)?;
        super::params::check_effect_pathfinder(C, effect, &params)?;
    }
    if params.get("onArt") == Some(&Value::Bool(true)) {
        let d = &s.doc()?.doc;
        for &(id, at, index) in targets {
            let Some(n) = d.node(id) else { continue };
            let effect = n.appearance.effects_at(at).and_then(|list| list.get(index));
            if effect.is_some_and(|e| effects::takes_on_art(&e.id)) && !accepts_on_art(d, n, at) {
                return Err(bad(C, ON_ART_TARGET));
            }
        }
    }
    if edited.iter().any(|e| texture_load_effect(e)) {
        load_texture(&mut params, C)?;
    }
    if edited.iter().any(|e| bevel_effect(e)) || kind == Some(effects::EXTRUDE) {
        super::bevels::resolve_custom(s, p, &mut params, C)?;
    }
    // The type each 3D effect already has, with nothing else to change, is no edit (and is not
    // checked again).
    let nothing_else = params.as_object().is_none_or(serde_json::Map::is_empty) && visible.is_none() && warp_id.is_none();
    if let Some(to) = kind
        && nothing_else
    {
        let d = &s.doc()?.doc;
        // The effects edited: a target without an effect at `index` is left as it is.
        let ids: Vec<&str> =
            targets.iter().filter_map(|&(id, at, index)| d.node(id)?.appearance.effects_at(at)?.get(index).map(|e| e.id.as_str())).collect();
        if !ids.is_empty() && ids.iter().all(|id| *id == to) {
            return with_render_warning(s, &targets.iter().map(|t| t.0).collect::<Vec<_>>(), json!({ "ids": [] }));
        }
    }
    // Pathfinder effects given the values they already evaluate with, and nothing else to change,
    // are no edit and record no undo step.
    if kind.is_none() && warp_id.is_none() && visible.is_none() {
        let d = &s.doc()?.doc;
        let fx: Vec<&Effect> = targets.iter().filter_map(|&(id, at, index)| d.node(id)?.appearance.effects_at(at)?.get(index)).collect();
        if !fx.is_empty() && fx.iter().all(|e| pathfinder_edit_changes_nothing(e, &params)) {
            return with_render_warning(s, &targets.iter().map(|t| t.0).collect::<Vec<_>>(), json!({ "ids": [] }));
        }
    }
    // An SVG filter is named by its id: another filter renames the effect.
    if edited.iter().any(|e| e == effects::SVG_FILTER)
        && let Some(xml) = params.get("xml").and_then(Value::as_str)
    {
        params["name"] = json!(svg_filter_name(s, xml, C)?);
    }
    let d = &s.doc()?.doc;
    let solids = targets.iter().filter(|_| visible != Some(false)).filter_map(|&(id, at, index)| {
        let n = d.node(id)?;
        effects::is_three_d(&n.appearance.effects_at(at)?.get(index)?.id).then_some(n)
    });
    let within = effects::three_d_document(d, solids);
    for &(id, target, index) in targets {
        let n = d.node(id).ok_or(EngineError::NoNode(id))?;
        let effect = n.appearance.effects_at(target).and_then(|fx| fx.get(index));
        if warp_id.is_some() && effect.is_some_and(|e| e.id.strip_prefix("warp.").and_then(effects::WarpStyle::from_id).is_none()) {
            return Err(bad(C, "warpStyle can only edit an applied Warp effect"));
        }
        if kind.is_some() && effect.is_some_and(|e| !effects::is_three_d(&e.id)) {
            return Err(bad(C, format!("object {} needs a 3D effect at index {index}", id.0)));
        }
        // Validate a Vector Halftone's resulting screen mode and ink visibility. A stored CMYK
        // effect with every ink hidden draws all four, so the inks the edit leaves out are shown.
        if let Some(e) = effect
            && e.id == vectorcraft_render::effects::addons::halftone::HALFTONE
            && let (Value::Object(cur), Value::Object(new)) = (&e.params, &params)
        {
            use vectorcraft_render::effects::addons::halftone::{INKS, ink_keys};
            let shows_all = halftone_hides_every_cmyk_ink(&e.params);
            // The check takes a switch as `true` or `false` only, and a file can store it as a number.
            let mut cur = cur.clone();
            effects::type_params(&e.id, &mut cur);
            let screens: serde_json::Map<String, Value> = INKS
                .iter()
                .map(|(ink, ..)| ink_keys(ink).1)
                .map(|key| {
                    let shown = (shows_all && !new.contains_key(&key)).then_some(Value::Bool(true));
                    let value = shown.or_else(|| new.get(&key).or_else(|| cur.get(&key)).cloned());
                    (key, value)
                })
                .chain(std::iter::once(("mode".to_owned(), new.get("mode").or_else(|| cur.get("mode")).cloned())))
                .filter_map(|(key, value)| Some((key, value?)))
                .collect();
            super::params::check_effect_halftone_inks(C, &e.id, &Value::Object(screens))?;
        }
        if let Some(e) = effect
            && effects::is_three_d(&e.id)
        {
            let to = kind.unwrap_or(&e.id);
            let mut prospective =
                if to == e.id { effects::merged_params(&e.id, &e.params) } else { effects::three_d_params_as(&e.id, &e.params, to) };
            if let (Some(cur), Value::Object(new)) = (prospective.as_object_mut(), effects::upgrade_params(to, &params)) {
                // A stored number or switch is checked as the effect draws it.
                effects::type_params(to, cur);
                cur.extend(new);
            }
            if let Some(name) = effects::missing_symbol(d, &prospective, Some(&e.params)) {
                return Err(bad(C, format!("no symbol named `{name}`")));
            }
            if visible != Some(false) {
                effects::validate_three_d_at_in(Some(&within), n, to, &prospective, (target, index)).map_err(|e| bad(C, e))?;
            } else {
                // Hidden, the effect draws nothing, so its object need not fit. The values given are
                // checked, and after a change of 3D type so is every value it keeps.
                let checked = if to == e.id { effects::upgrade_params(to, &params) } else { prospective };
                effects::validate_three_d_params(to, &checked).map_err(|e| bad(C, e))?;
            }
        }
    }
    // Supplying the current 3D or Vector Halftone values, including omitted defaults and numeric JSON
    // representations, must not rewrite the effect or make an otherwise unchanged preview into an Undo step.
    // A `visible` equal to the effect's own is no change either.
    if kind.is_none() && warp_id.is_none() {
        let d = &s.doc()?.doc;
        let fx: Vec<&Effect> = targets.iter().filter_map(|&(id, at, index)| d.node(id)?.appearance.effects_at(at)?.get(index)).collect();
        if !fx.is_empty()
            && fx.iter().all(|e| {
                visible.is_none_or(|v| v == e.visible) && (three_d_edit_changes_nothing(e, &params) || halftone_edit_changes_nothing(e, &params))
            })
        {
            return with_render_warning(s, &targets.iter().map(|t| t.0).collect::<Vec<_>>(), json!({ "ids": [] }));
        }
    }
    // The effect edited, when every target has one at `index` and all are the same: a dialog's
    // preview names its step after it.
    let one = edited.first().filter(|e| edited.len() == targets.len() && edited.iter().all(|other| other == *e)).cloned().unwrap_or_default();
    let ids = s.edit_effect(&one, |s| {
        edit_effects_on(s, targets, C, "Effect Options", &format!("{C}: no effect at index {index}"), |fx, index| {
            let Some(e) = fx.get_mut(index) else { return false };
            if let Some(id) = &warp_id {
                e.id.clone_from(id);
            }
            if let Some(to) = kind
                && e.id != to
            {
                e.params = effects::three_d_params_as(&e.id, &e.params, to);
                e.id = to.to_string();
            }
            // `params: {}` with the effect's own visibility leaves this effect as it is, even when
            // another target's visibility changes.
            let unchanged = params.as_object().is_some_and(serde_json::Map::is_empty) && visible.is_none_or(|v| v == e.visible);
            let shows_all = !unchanged && e.id == vectorcraft_render::effects::addons::halftone::HALFTONE && halftone_hides_every_cmyk_ink(&e.params);
            let given = earlier.given(&e.id).unwrap_or(&params);
            if let (Value::Object(mut new), cur) = (effects::upgrade_params(&e.id, given), &mut e.params) {
                if !cur.is_object() {
                    *cur = effects::merged_params(&e.id, &Value::Null);
                }
                // Earlier parameters (a Perspective strength, a light by azimuth and elevation) take
                // their current form first, so the new values replace them and the rest is kept.
                *cur = effects::upgrade_params(&e.id, cur);
                if let Value::Object(m) = cur {
                    // A stored CMYK halftone with every ink hidden draws all four: the inks the edit
                    // leaves out are stored as shown, so the edit draws what the dialog showed.
                    if shows_all {
                        for (ink, ..) in vectorcraft_render::effects::addons::halftone::INKS {
                            m.insert(vectorcraft_render::effects::addons::halftone::ink_keys(ink).1, json!(true));
                        }
                    }
                    effects::edit_settled(&e.id, m, &mut new);
                    effects::pick_reference(&e.id, m, &mut new);
                    m.extend(new);
                }
            }
            if let Some(v) = visible {
                e.visible = v;
            }
            true
        })
    })?;
    with_render_warning(s, &ids, json!({ "ids": ids_json(&ids) }))
}

/// Does effect `id` take a `bevel` (Extrude & Bevel, Extrude & Bevel (Classic)), which may be a
/// custom bevel given by name?
fn bevel_effect(id: &str) -> bool {
    id == effects::EXTRUDE || id == effects::CLASSIC_EXTRUDE
}

/// Whether validated parameters leave a 3D effect unchanged, including values supplied by its defaults.
/// A surface directly on a top-level `mapArt` entry compares as stored. The effect skips a map
/// with a surface of `1.0`, so giving it `1` changes the effect.
fn three_d_edit_changes_nothing(effect: &Effect, params: &Value) -> bool {
    if !effects::is_three_d(&effect.id) {
        return false;
    }
    let upgraded = effects::upgrade_params(&effect.id, params);
    let Some(given) = upgraded.as_object() else { return true };
    let current = effects::drawn_params(&effect.id, &effect.params);
    if let Some(stored) = current.get("mapArt").and_then(Value::as_array)
        && let Some(edited) = given.get("mapArt").and_then(Value::as_array)
        && stored.iter().zip(edited).any(|(a, b)| a.get("surface") != b.get("surface"))
    {
        return false;
    }
    has_drawn_values(&effect.id, &current, given)
}

/// Whether `current`, the parameters that effect `id` draws with, have each of the values `given`, whichever way
/// a file stores them: a depth of 30 is that of a stored `"30 pt"`.
fn has_drawn_values(id: &str, current: &Value, given: &serde_json::Map<String, Value>) -> bool {
    let mut given = given.clone();
    effects::type_params(id, &mut given);
    given.iter().all(|(key, value)| current.get(key).is_some_and(|drawn| same_three_d_value(drawn, value)))
}

/// Whether stored Vector Halftone `params` have CMYK screens with every ink hidden, which the
/// commands refuse and the effect draws with all four inks.
fn halftone_hides_every_cmyk_ink(params: &Value) -> bool {
    use vectorcraft_render::effects::addons::halftone::{HALFTONE, INKS, ink_keys};
    let merged = effects::merged_params(HALFTONE, params);
    merged.get("mode").and_then(Value::as_str).is_some_and(|mode| mode.eq_ignore_ascii_case("cmyk"))
        && INKS.iter().all(|(ink, ..)| !effects::flag(&merged, &ink_keys(ink).1, true))
}

/// Whether validated parameters leave a Vector Halftone unchanged, including values supplied by its
/// defaults (an ink's angle and visibility among them).
fn halftone_edit_changes_nothing(effect: &Effect, params: &Value) -> bool {
    use vectorcraft_render::effects::addons::halftone::{HALFTONE, INKS, ink_keys};
    if effect.id != HALFTONE {
        return false;
    }
    let Some(given) = params.as_object() else { return true };
    let mut current = effects::drawn_params(&effect.id, &effect.params);
    // Stored CMYK settings with every ink hidden draw all four inks, so the edit is compared with all of them
    // shown: hiding one is a change, and repeating another value is none.
    if halftone_hides_every_cmyk_ink(&effect.params) {
        for (ink, ..) in INKS {
            current[ink_keys(ink).1] = true.into();
        }
    }
    has_drawn_values(&effect.id, &current, given)
}

/// Compare JSON numbers by value and arrays and objects by their structure and components.
fn same_three_d_value(stored: &Value, given: &Value) -> bool {
    if stored == given {
        return true;
    }
    match (stored, given) {
        (Value::Number(a), Value::Number(b)) if a.is_f64() || b.is_f64() => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_three_d_value(a, b)),
        (Value::Object(a), Value::Object(b)) => a.len() == b.len() && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| same_three_d_value(a, b))),
        _ => false,
    }
}

/// Does merging `params` into Pathfinder effect `e` leave it drawing as it does: the same Pathfinder
/// Options ([`effects::PathfinderEffectOptions`], so an effect saved without them and given their
/// defaults is unchanged), each option given equal to the one it stores (a precision that Scale
/// Strokes & Effects took past its range evaluates at the bound but is still edited), and every
/// other value given equal to the one it has (a number by its value, so a Soft Mix `mixingRate` of 50
/// over a stored 50.0 is unchanged)? A stored value counts as the number or the switch that the effect
/// draws with ([`effects::drawn_params`]).
fn pathfinder_edit_changes_nothing(e: &Effect, params: &Value) -> bool {
    if !effects::takes_pathfinder_options(&e.id) {
        return false;
    }
    let Some(mut given) = params.as_object().filter(|m| !m.is_empty()).cloned() else { return true };
    effects::type_params(&e.id, &mut given);
    let current = effects::drawn_params(&e.id, &e.params);
    let mut after = current.clone();
    if let Value::Object(m) = &mut after {
        m.extend(given.clone());
    }
    // Two integers compare exactly, and a float compares with any number by value.
    let same_value = |a: &Value, b: &Value| a == b || ((a.is_f64() || b.is_f64()) && a.as_f64().is_some_and(|x| b.as_f64() == Some(x)));
    let others_same = given.iter().filter(|(k, _)| !effects::PATHFINDER_OPTION_KEYS.contains(&k.as_str())).all(|(k, v)| match current.get(k) {
        Some(c) => same_value(c, v),
        // An effect without it applies to the members, as with false.
        None => k == effects::PATHFINDER_AFTER_PAINT && *v == Value::Bool(false),
    });
    let stored_same = given
        .iter()
        .filter(|(k, _)| effects::PATHFINDER_OPTION_KEYS.contains(&k.as_str()))
        .all(|(k, v)| e.params.get(k).is_none() || current.get(k).is_some_and(|stored| same_value(stored, v)));
    others_same && stored_same && effects::PathfinderEffectOptions::from_params(&current) == effects::PathfinderEffectOptions::from_params(&after)
}

// ---------- Load Texture ----------

/// Effect › Distort › Glass.
const GLASS: &str = "distort.glass";
/// Effect › Texture › Texturizer.
const TEXTURIZER: &str = "texture.texturizer";
/// Effect › Artistic › Rough Pastels.
const ROUGH_PASTELS: &str = "artistic.roughPastels";

/// Does effect `id` have Load Texture: a `textureImage` that `effect.apply` reads from an image
/// file (Glass, Texturizer, Rough Pastels)?
pub(crate) fn texture_load_effect(id: &str) -> bool {
    id == GLASS || id == TEXTURIZER || id == ROUGH_PASTELS
}

/// Glass's `textureImage` in `params` as Glass stores it: an image file (`{path}`, or `{name?,
/// dataBase64}`) is read with [`read_texture_image`] and picked (`texture: "loaded"`) unless
/// `params` give a `texture`; a string must be a texture as Glass stores it.
fn load_texture(params: &mut Value, cmd: &str) -> Result<()> {
    let pick = params.get("texture").is_none();
    let Some(v) = params.get_mut(effects::pixel::TEXTURE_IMAGE) else { return Ok(()) };
    match v {
        Value::String(s) if effects::pixel::texture(s).is_some() => {}
        Value::Object(_) => {
            *v = json!(read_texture_image(v, cmd)?);
            if pick {
                params["texture"] = json!(effects::pixel::LOADED);
            }
        }
        _ => return Err(bad(cmd, TEXTURE_FORMS)),
    }
    Ok(())
}

/// Reads a texture image from `{path}` or `{name?, dataBase64}` and returns the effect's stored string.
pub fn read_texture_image(value: &Value, cmd: &str) -> Result<String> {
    let bytes = fileio::source(value, cmd)?.bytes;
    fileio::texture_image(&bytes).map_err(|e| match e {
        EngineError::Cancelled => e,
        e => bad(cmd, format!("textureImage: {e}")),
    })
}

/// The refusal of a `textureImage` that is neither a file nor a stored texture.
const TEXTURE_FORMS: &str = "textureImage: give {path} or {name, dataBase64} of an image file, or a texture as effect.list gives it";

/// Refuses the `textureImage` `texture` of command `cmd` when it is of no type [`load_texture`] takes, or when it names a
/// file with a `path`, `name` or `dataBase64` that is not text. It reads no file, so the steps of a batch are checked
/// with it before the first one runs.
pub(super) fn check_texture_type(cmd: &str, texture: &Value) -> Result<()> {
    match texture {
        Value::String(_) => Ok(()),
        Value::Object(_) => ["path", "name", "dataBase64"].into_iter().try_for_each(|key| super::text_or_null(texture, key, cmd).map(drop)),
        _ => Err(bad(cmd, TEXTURE_FORMS)),
    }
}

// ---------- Expand Appearance ----------

/// Has `n` an appearance Expand Appearance turns into objects: a path that isn't basic (several
/// fills or strokes, effects, transparency of a fill or stroke, a brush), a group or layer with
/// fills, strokes or effects of its own or such members, other objects with effects, type with
/// fills or strokes of its own, or a symbol instance whose active fill or stroke has a geometry or
/// raster effect ([`effects::has_item_geometry`], [`effects::has_instance_row_raster`])? The
/// clipping path of a clip group in it counts by [`clip_expandable`].
pub(crate) fn expandable(n: &Node) -> bool {
    expandable_except(n, &[])
}

/// [`expandable`], leaving out the objects `skip` lists and what they hold.
pub(crate) fn expandable_except(n: &Node, skip: &[NodeId]) -> bool {
    if skip.contains(&n.id) {
        return false;
    }
    match &n.kind {
        NodeKind::Path { clipping: true, .. } | NodeKind::Path { guide: true, .. } => false,
        NodeKind::Path { .. } | NodeKind::Compound { .. } => !n.appearance.is_basic() || vectorcraft_brush::has_brush(n),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            let clip = n.clipping_path_index();
            let member =
                |(i, c): (usize, &Arc<Node>)| if clip == Some(i) { clip_expandable(c, &|id| skip.contains(id)) } else { expandable_except(c, skip) };
            !n.appearance.items.is_empty() || !n.appearance.effects.is_empty() || children.iter().enumerate().any(member)
        }
        NodeKind::Text(_) => {
            !n.appearance.items.is_empty()
                || !n.appearance.effects.is_empty()
                || n.type_path_shape().is_some_and(|frame| expandable_except(&frame, skip))
        }
        NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => {
            effects::has_item_geometry(n) || effects::has_instance_row_raster(n) || !n.appearance.effects.is_empty()
        }
        _ => !n.appearance.effects.is_empty(),
    }
}

/// Does Expand Appearance change `clip`, the clipping path of a clip group: it has effects
/// ([`effects::clip_has_effects`]), or it paints with an appearance that expands?
/// A path marked as a clipping path keeps its effects. One that holds an object `skipped` lists is
/// left as it is.
fn clip_expandable(clip: &Node, skipped: &dyn Fn(&NodeId) -> bool) -> bool {
    if matches!(clip.kind, NodeKind::Path { clipping: true, .. } | NodeKind::Path { guide: true, .. }) {
        return false;
    }
    if !effects::clip_has_effects(clip) && !(expandable(clip) && effects::clip_paints(clip)) {
        return false;
    }
    !clip_contains_skipped(clip, skipped)
}

/// Does the clipping path contain protected artwork?
fn clip_contains_skipped(clip: &Node, skipped: &dyn Fn(&NodeId) -> bool) -> bool {
    let mut holds = false;
    clip.walk(&mut |c| holds |= skipped(&c.id));
    holds
}

/// Does a member of a clipping region have effects to bake?
fn clip_member_expandable(n: &Node, skipped: &dyn Fn(&NodeId) -> bool) -> bool {
    !matches!(n.kind, NodeKind::Path { guide: true, .. }) && effects::clip_has_effects(n) && !clip_contains_skipped(n, skipped)
}

/// Does a clip group's clipping path expand?
pub(super) fn clipping_child_expandable(n: &Node) -> bool {
    n.clipping_path().is_some_and(|clip| clip_expandable(clip, &|_| false))
}

/// Where a clipping path holds an object ([`clip_place`]).
#[derive(Clone, Copy, PartialEq, Debug)]
enum ClipPlace {
    /// The object is the clipping path of this clip group or clipping layer, or one of its painted pieces.
    Clips(NodeId),
    /// The object is in another object that is a clipping path, and paints nothing.
    Inside,
}

/// Is `id` a clipping path of `d`, or in one? The art that a nested clip group clips is not in a
/// clipping path, even when that clip group is one.
fn clip_place(d: &Document, id: NodeId) -> Option<ClipPlace> {
    let up = d.ancestry(id)?;
    for pair in up.windows(2).rev() {
        let &[parent, child] = pair else { return None };
        let p = d.node(parent)?;
        if !p.clips() {
            continue;
        }
        if p.clipping_path().is_none_or(|c| c.id != child) {
            return None;
        }
        // The clipping path of a clip group that is one itself paints nothing either.
        let paints = (child == id || d.node(child)?.extras().clip_pieces) && clip_place(d, parent).is_none();
        return Some(if paints { ClipPlace::Clips(parent) } else { ClipPlace::Inside });
    }
    None
}

/// [`expandable_except`] of object `id` of `drawn` where it is: as a clipping path or in one
/// ([`clip_expandable`]), or as ordinary art.
pub(super) fn expandable_in(drawn: &DrawnFills, id: NodeId, skip: &[NodeId]) -> bool {
    let d = drawn.d;
    d.node(id).is_some_and(|n| match clip_place(d, id) {
        Some(ClipPlace::Clips(group)) => d.node(group).and_then(Node::clipping_path).is_some_and(|clip| {
            let skipped = |id: &NodeId| skip.contains(id);
            !skip.contains(&group)
                && clip_expandable(clip, &skipped)
                && (!hides_fills(d, clip) || clip_expandable(&drawn_clip(drawn, clip).0, &skipped))
        }),
        Some(ClipPlace::Inside) => clip_member_expandable(n, &|id| skip.contains(id)),
        None if !expandable_except(n, skip) => false,
        None if !hides_fills(d, n) => true,
        None => {
            let unseen = drawn.unseen_in(n, false);
            let form = d.expandable_with_open_fills_hidden(n, false, &BAKES, &unseen);
            expandable_except(&form, &skip.iter().chain(&unseen.left).copied().collect::<Vec<_>>())
        }
    })
}

/// Does object `n` of `d` follow Don't Fill Open Paths, which is on, while `d` has the fills it hides?
fn hides_fills(d: &Document, n: &Node) -> bool {
    !d.hides_open_fills() && d.hides_open_fill_of(n.id)
}

/// A document with the form that Don't Fill Open Paths draws it in, made once for all the objects that
/// are looked at, when the first of them needs it.
pub(super) struct DrawnFills<'a> {
    d: &'a Document,
    /// The drawn form, and whether the setting leaves the art of the symbols and patterns alone. That
    /// art shows in objects that the setting does not change.
    shown: OnceCell<(Cow<'a, Document>, bool)>,
}

impl<'a> DrawnFills<'a> {
    pub(super) fn of(d: &'a Document) -> Self {
        Self { d, shown: OnceCell::new() }
    }

    /// [`unseen_in`] of an object of the document.
    fn unseen_in(&self, n: &Node, clip: bool) -> open_fills::Unseen {
        let d = self.d;
        let (shown, direct) = self.shown.get_or_init(|| {
            let shown = d.with_open_fills_hidden();
            let direct = d.symbols.iter().zip(&shown.symbols).all(|(a, b)| Arc::ptr_eq(&a.art, &b.art))
                && d.patterns.iter().zip(&shown.patterns).all(|(a, b)| a.art.iter().zip(&b.art).all(|(a, b)| Arc::ptr_eq(a, b)));
            (shown, direct)
        });
        unseen_as_shown((d, shown, *direct), n, clip)
    }
}

/// Does object `n` of `drawn` draw nothing because Don't Fill Open Paths hides its fills?
pub(super) fn only_hidden_fills(drawn: &DrawnFills, n: &Node) -> bool {
    hides_fills(drawn.d, n) && !effects::has_crop_marks(n) && drawn.unseen_in(n, false).objects.contains(&n.id)
}

/// The objects in object `n` of `drawn`, with what they hold, that Expand Appearance leaves as they are
/// because Don't Fill Open Paths keeps them from drawing.
pub(super) fn left_unseen(drawn: &DrawnFills, n: &Node) -> HashSet<NodeId> {
    let mut all = HashSet::new();
    if hides_fills(drawn.d, n) {
        let left = drawn.unseen_in(n, false).left;
        n.walk(&mut |c| {
            if left.contains(&c.id) {
                c.walk(&mut |c| {
                    all.insert(c.id);
                });
            }
        });
    }
    all
}

/// Clipping path `clip` of `drawn` as Expand Appearance takes it apart
/// ([`Document::expandable_with_open_fills_hidden`]), and what in it only the setting hides.
fn drawn_clip(drawn: &DrawnFills, clip: &Node) -> (Node, open_fills::Unseen) {
    let d = drawn.d;
    let unseen = if hides_fills(d, clip) { drawn.unseen_in(clip, true) } else { Default::default() };
    (d.expandable_with_open_fills_hidden(clip, true, &BAKES, &unseen).into_owned(), unseen)
}

/// Does Expand Appearance bake effect `e` into the paths it reshapes? Raster effects become images, and
/// color adjustments do not change the path.
fn bakes(e: &Effect) -> bool {
    e.visible && !effects::is_raster(&e.id) && !effects::is_adjustment(&e.id)
}

/// Can effect `e` close an open path when Expand Appearance [bakes] it into the path?
fn can_close(e: &Effect) -> bool {
    // Offset Path by less than this leaves the path as it is.
    let still = e.id == "path.offsetPath" && number(&e.params, "offset").is_some_and(|by| by.abs() < 1e-9);
    // Crop Marks adds art around the path.
    bakes(e) && !still && !open_fills::keeps_ends(&e.id) && e.id != effects::CROP_MARKS
}

/// [`can_close`], without the effects that leave a path of open subpaths open: they only open closed
/// ones.
fn can_close_open(e: &Effect) -> bool {
    can_close(e) && !open_fills::keeps_open(&e.id)
}

/// What Expand Appearance does with effects.
const BAKES: open_fills::Bakes =
    open_fills::Bakes { bakes, closes: can_close_open, parts: can_close, images: |e| e.visible && effects::is_raster(&e.id) };

/// The symbols that the instances in an object under Expand Appearance place for it alone: art as Don't
/// Fill Open Paths draws it, under names of their own.
#[derive(Default)]
struct DrawnSymbols(HashMap<(String, PlacedArt), String>);

/// What reshapes the art that a symbol instance places.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct PlacedArt {
    /// Is an effect baked into it?
    baked: bool,
    /// Can such an effect close a path of open subpaths ([`can_close_open`])?
    closes: bool,
    /// Can one close an open piece of a path that also has closed subpaths ([`can_close`])?
    parts: bool,
    /// Can the overrides of an instance change what it paints?
    overridden: bool,
}

impl DrawnSymbols {
    /// Point the instances in `n` that a baked effect reshapes at such symbols. `around`: what reshapes
    /// `n`. A Pathfinder operation and a compound shape join the art of their instances as it is drawn.
    fn place(&mut self, d: &mut Document, n: &mut Node, around: PlacedArt) {
        let around = if open_fills::joins_members(Some(&*d), n) { PlacedArt { baked: true, closes: true, parts: true, ..around } } else { around };
        let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
        let items = n.appearance.items.iter().filter(|_| instance).flat_map(|i| i.effects());
        let fx: Vec<&Effect> = n.appearance.effects.iter().chain(items).collect();
        let at = PlacedArt {
            baked: around.baked || fx.iter().any(|e| bakes(e)),
            closes: around.closes || fx.iter().any(|e| can_close_open(e)),
            parts: around.parts || fx.iter().any(|e| can_close(e)),
            overridden: around.overridden || !n.extras().symbol_overrides.is_empty(),
        };
        if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind {
            // The art of a placed document follows the setting of its own file.
            if at.baked && !symbol.starts_with(vectorcraft_doc::placed_document::RESOURCE_PREFIX) {
                *symbol = self.symbol(d, symbol, at);
            }
            return;
        }
        for c in n.children_mut().into_iter().flatten() {
            let mut places = false;
            c.walk(&mut |c| places |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
            if places {
                self.place(d, Arc::make_mut(c), at);
            }
        }
    }

    /// The name of the symbol that stands for `name`; that itself when the document has none.
    fn symbol(&mut self, d: &mut Document, name: &str, at: PlacedArt) -> String {
        let key = (name.to_string(), at);
        if let Some(made) = self.0.get(&key) {
            return made.clone();
        }
        let Some(own) = d.symbol(name).cloned() else { return name.to_string() };
        // A fill that an instance gives a path of open and closed subpaths goes by the art as it is drawn.
        let closes = at.closes || at.overridden && at.parts && open_fills::has_closed_part(&own.art);
        let mut made = format!("{name}\0{closes}");
        while d.symbol(&made).is_some() || self.0.values().any(|other| *other == made) {
            made.push('\0');
        }
        self.0.insert(key, made.clone());
        let baked = if closes { None } else { super::live::with_baked_blends(d, &own.art, true, &bakes, &HashSet::new()) };
        let baked = baked.map_or_else(|| own.art.clone(), Arc::new);
        let mut art = if closes {
            let mut art = d.with_open_fills_hidden().symbol(name).map_or_else(|| (*own.art).clone(), |s| (*s.art).clone());
            open_fills::keep_masks(&mut art, &own.art);
            art
        } else {
            let form = (!at.overridden).then(|| open_fills::expandable_symbol_art(d, &baked, at.parts, &BAKES)).flatten();
            form.unwrap_or_else(|| (*baked).clone())
        };
        // An override can give a path a stroke, which its raster effects then draw with.
        if !at.overridden {
            without_blank_images(d, &mut art, &baked);
        }
        self.place(d, &mut art, at);
        d.symbols.push(vectorcraft_doc::Symbol { name: made.clone(), art: Arc::new(art), dynamic: own.dynamic });
        if let Some(slices) = d.symbol_nine_slice(name) {
            d.set_symbol_nine_slice(&made, Some(slices));
        }
        made
    }

    /// Take the symbols from `d` again, and point the instances of them left in `art` at the document's.
    fn remove(self, d: &mut Document, art: Option<&mut Node>) {
        fn rename(n: &mut Node, names: &HashMap<String, String>) {
            if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind {
                if let Some(own) = names.get(symbol) {
                    symbol.clone_from(own);
                }
                return;
            }
            for c in n.children_mut().into_iter().flatten() {
                let mut places = false;
                c.walk(&mut |c| places |= matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if names.contains_key(symbol)));
                if places {
                    rename(Arc::make_mut(c), names);
                }
            }
        }
        if self.0.is_empty() {
            return;
        }
        let names: HashMap<String, String> = self.0.into_iter().map(|((own, _), made)| (made, own)).collect();
        for made in names.keys().filter(|made| d.symbol_nine_slice(made).is_some()).collect::<Vec<_>>() {
            d.set_symbol_nine_slice(made, None);
        }
        d.symbols.retain(|s| !names.contains_key(&s.name));
        if let Some(art) = art {
            rename(art, &names);
        }
    }
}

/// Object `n` of `d` expanded as Don't Fill Open Paths draws it
/// ([`Document::expandable_with_open_fills_hidden`]). `expand` gets the form to expand, and the art it
/// gives keeps the fills that the setting hides. An object that draws nothing with the setting on, `n`
/// or one in it, is left as it is where expanding would take its fill away ([`unseen_in`]). `before`:
/// the document as it was before a command that expands several objects of it.
fn expand_as_drawn(
    d: &mut Document,
    n: Node,
    before: Option<&DrawnFills>,
    skip: &mut AppearanceSkip,
    expand: impl FnOnce(&mut Document, Node, &mut AppearanceSkip) -> Option<Node>,
) -> Option<Node> {
    if !hides_fills(d, &n) {
        return expand(d, n, skip);
    }
    let look = |d: &Document, n: &Node| before.map_or_else(|| unseen_in(d, n, false), |b| b.unseen_in(n, false));
    let mut unseen = look(d, &n);
    if unseen.left.contains(&n.id) {
        return None;
    }
    // A blend's steps have the colors that are drawn.
    let n = match super::live::with_baked_blends(d, &n, false, &bakes, &unseen.left) {
        Some(baked) => {
            unseen = look(d, &baked);
            baked
        }
        None => n,
    };
    let mut form = d.expandable_with_open_fills_hidden(&n, false, &BAKES, &unseen).into_owned();
    d.name_expandable(&n, &mut form, &unseen);
    let mut symbols = DrawnSymbols::default();
    symbols.place(d, &mut form, PlacedArt::default());
    let left: Vec<NodeId> = unseen.left.iter().copied().filter(|id| skip.other.insert(*id)).collect();
    let mut art = expand(d, form.clone(), skip);
    for id in &left {
        skip.other.remove(id);
    }
    symbols.remove(d, art.as_mut());
    let mut art = art?;
    if open_fills::settle_expanded(&mut art, &n, &form, &unseen) {
        effects::fresh_ids(d, &mut art, &mut HashSet::new());
    }
    Some(art)
}

/// The objects in `n`, an object of `d`, that draw something only without Don't Fill Open Paths, which
/// is on. `clip`: `n` is a clipping path or in one.
fn unseen_in(d: &Document, n: &Node, clip: bool) -> open_fills::Unseen {
    DrawnFills::of(d).unseen_in(n, clip)
}

/// [`unseen_in`] of an object of a document that is drawn as `shown`. `direct`: see [`DrawnFills`].
fn unseen_as_shown((d, shown, direct): (&Document, &Document, bool), n: &Node, clip: bool) -> open_fills::Unseen {
    /// Does `n` draw anything besides its own Crop Marks?
    fn draws(d: &Document, n: &Node) -> bool {
        // Art at 0% opacity counts: it is there with the setting off too.
        let mut left = effects::MAX_LOOKED_AT;
        let mut unmarked = Cow::Borrowed(n);
        if effects::has_crop_marks(n) {
            unmarked.to_mut().appearance.effects.retain(|e| !(e.visible && e.id == effects::CROP_MARKS));
        }
        effects::art_draws(d, &unmarked, true, &mut left, &mut |_, _, _| None) || adds_art(d, n, &mut Default::default())
    }
    /// Has an object that draws in `n`, or in a pattern that paints `n`, Crop Marks, or it or `n` a
    /// plug-in effect that paints its own pieces? Both draw without a fill. `seen`: the symbols and
    /// the patterns looked at.
    fn adds_art<'a>(d: &'a Document, n: &'a Node, seen: &mut [HashSet<&'a str>; 2]) -> bool {
        let paints = |e: &Effect| e.visible && vectorcraft_plugins::effect::plugin_id(&e.id).is_some_and(vectorcraft_plugins::effect::paints_output);
        let draws = |i: &AppearanceItem| i.visible() && !matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0) && !open_fills::fills_nothing(n, i);
        let mut marked = |c: &'a Node| effects::has_crop_marks(c) || adds_art(d, c, seen);
        // A plug-in on a fill or stroke that paints nothing does not run.
        let rows = n.appearance.items.iter().filter(|i| effects::paints(i)).flat_map(|i| i.effects());
        if n.appearance.effects.iter().chain(rows).any(paints) || n.children().into_iter().flatten().any(|c| c.visible && marked(c)) {
            return true;
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && seen[0].insert(symbol)
            && d.symbol(symbol).is_some_and(|s| effects::has_crop_marks(&s.art) || adds_art(d, &s.art, seen))
        {
            return true;
        }
        n.appearance.items.iter().filter(|i| draws(i)).any(|i| {
            // A placement without an inverse draws no tiles.
            matches!(i.paint(), Paint::Pattern { pattern, xf }
                if xf.inverse().is_finite()
                    && seen[1].insert(pattern)
                    && d.pattern(pattern).is_some_and(|p| p.art.iter().any(|c| effects::has_crop_marks(c) || adds_art(d, c, seen))))
        })
    }
    /// `drawn`: `n` as `shown` draws it. `direct`: an object in it that is the same one draws the same.
    fn look((d, shown, direct): (&Document, &Document, bool), n: &Node, drawn: &Node, clip: bool, out: &mut open_fills::Unseen) {
        if open_fills::joins_members(Some(d), n) {
            return;
        }
        let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        if (!path || open_fills::fills_open_path(n)) && !draws(shown, drawn) && (path || draws(d, n)) {
            let rows = n.appearance.items.iter().filter(|i| i.visible()).flat_map(|i| i.effects());
            let fx: Vec<&Effect> = n.appearance.effects.iter().chain(rows).collect();
            // An effect that opens closed subpaths keeps the fills of open ones.
            let open = (path || is_container(n)) && !open_fills::has_closed_part(n);
            let closes = fx.iter().any(|e| if open { can_close_open(e) } else { can_close(e) });
            if effects::has_crop_marks(n) && !closes {
                out.bare.insert(n.id);
            } else if clip {
                out.clips.insert(n.id);
            } else {
                out.objects.insert(n.id);
                if closes || fx.iter().any(|e| (BAKES.images)(e)) {
                    out.left.insert(n.id);
                }
            }
        }
        if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &n.kind {
            let clip_at = n.clipping_path_index();
            for (i, (c, drawn)) in children.iter().zip(drawn.children().into_iter().flatten()).enumerate() {
                if !(direct && Arc::ptr_eq(c, drawn)) {
                    look((d, shown, direct), c, drawn, clip || clip_at == Some(i), out);
                }
            }
        }
    }
    let drawn = d.with_open_fills_hidden_in(n);
    let mut out = open_fills::Unseen::default();
    if !(direct && matches!(drawn, Cow::Borrowed(_))) {
        look((d, shown, direct), n, &drawn, clip, &mut out);
    }
    out
}

/// `art`, the art of a symbol of `d`, without the raster effects that would make images of nothing: those
/// of an object that Don't Fill Open Paths leaves with nothing to draw, and of a hidden fill. `own`: the
/// art as the symbol has it, with the same ids.
fn without_blank_images(d: &Document, art: &mut Node, own: &Node) {
    fn strip(d: &Document, n: &mut Node, unseen: &open_fills::Unseen) {
        if open_fills::joins_members(Some(d), n) {
            return;
        }
        let blank = [&unseen.objects, &unseen.clips, &unseen.bare].iter().any(|ids| ids.contains(&n.id));
        let open = open_fills::fills_open_path(n);
        let images = |fx: &[Effect]| fx.iter().any(BAKES.images);
        if (blank || open) && (images(&n.appearance.effects) || n.appearance.items.iter().any(|i| images(i.effects()))) {
            let ap = &mut n.appearance;
            if blank {
                ap.effects.retain(|e| !(BAKES.images)(e));
            }
            for i in ap.items.iter_mut().filter(|i| blank || i.is_fill()) {
                i.effects_mut().retain(|e| !(BAKES.images)(e));
            }
        }
        if is_container(n) {
            for c in n.children_mut().into_iter().flatten() {
                strip(d, Arc::make_mut(c), unseen);
            }
        }
    }
    let unseen = unseen_in(d, own, false);
    strip(d, art, &unseen);
}

/// Does a directly targeted clipping path have an expandable appearance?
pub(super) fn clipping_expandable_at(drawn: &DrawnFills, id: NodeId) -> bool {
    clip_place(drawn.d, id).is_some() && expandable_in(drawn, id, &[])
}

fn can_expand(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    let ids = appearance_targets(s, &Value::Null).map_err(|e| e.to_string())?;
    let d = &s.doc().map_err(|e| e.to_string())?.doc;
    // The art of a graph design in a series, selected or inside a selected graph, is drawn again from the design.
    let ids = super::appearance::drop_design_art(d, ids);
    // A dimension selected with the art it measures is left as it is.
    let mut kept = super::dimension::with_their_art(d, &ids);
    kept.extend(super::appearance::design_art_in(d, &ids));
    let drawn = DrawnFills::of(d);
    if ids.iter().any(|id| expandable_in(&drawn, *id, &kept)) {
        Ok(())
    } else {
        Err("select (or target) objects whose appearance isn't basic".into())
    }
}

fn is_container(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
}

/// Evaluate each visible envelope with Distort Appearance in art `n` that an image is made of
/// ([`effects::expand_live_deep_for_drawing`]). Skip hidden objects, template layers, and objects
/// at zero opacity outside a knockout group. Inside an expansion that requires complete outlines
/// ([`RasterBudget::try_complete`]), a stroke that such an envelope cannot outline completely then
/// fails the expansion ([`effects::live_outlines_failed`]).
fn check_envelope_outlines(d: &Document, n: &Node, parent_knockout: bool) {
    if !n.visible || n.is_template() || (n.opacity <= 0.0 && !parent_knockout) {
        return;
    }
    if matches!(&n.kind, NodeKind::Envelope { options, .. } if options.distort_appearance) {
        effects::expand_live_deep_for_drawing(Some(d), n);
        return;
    }
    let knockout = n.knocks_out(parent_knockout);
    for c in n.children().into_iter().flatten() {
        check_envelope_outlines(d, c, knockout);
    }
}

/// The raster effects of `n` (its own, and those of its fills and strokes below `row`, see
/// [`rasterfx::split_at`]) as an embedded image rendered at the document's raster effects
/// resolution or a Rasterize effect's finer one, with whether they all paint below it (shadows
/// and outer glows: the image then holds just them, and paints with their blend mode when they
/// all use one). A group's or layer's image leaves out its members' raster effects, which are
/// expanded with them, but its shadows and glows fall from what those effects paint too. `None`
/// when it has none.
/// With `whole_object`, the image includes the art, its copies, and their raster effects.
/// `Err` when that image would take `budget` past its limits: the object then stays as it is.
fn raster_image(
    d: &mut Document,
    n: &Node,
    row: usize,
    whole_object: bool,
    budget: &mut RasterBudget,
) -> std::result::Result<Option<(Node, bool)>, OverBudget> {
    let fx = rasterfx::raster_fx_below(n, row);
    if fx.is_empty() {
        return Ok(None);
    }
    let mut lower = rasterfx::with_taken_knockout(n, budget.knocked_out);
    // The others are part of the silhouette that casts its own, without their shadows in the image.
    let casts_own = !effects::raster_effects(&n.appearance.effects).is_empty();
    if row < n.appearance.items.len() {
        if !(casts_own && vectorcraft_render::casts_alone(n, row)) {
            rasterfx::strip_raster_rows(lower.to_mut(), row);
        } else if rasterfx::shadows_hold_row(n, row) {
            lower = std::borrow::Cow::Owned(rasterfx::casting_group(d, n));
        }
    }
    let n = &*lower;
    check_envelope_outlines(d, n, false);
    if effects::live_outlines_failed() {
        return Ok(None);
    }
    let below = !whole_object && fx.iter().all(effects::RasterFx::is_below);
    let (images, pixels) =
        budget.with_render_allowance(|| (rasterfx::raster_images(d, n, below, true), rasterfx::raster_pixels(d, n, below, true)))?;
    let kept = (budget.images, budget.pixels);
    budget.take(images, pixels)?;
    let contours = rasterfx::contour_counts();
    let Ok(mut image) = budget.with_render_allowance(|| rasterfx::raster_image(d, n, below, true)) else {
        (budget.images, budget.pixels) = kept;
        return Err(OverBudget);
    };
    if let Some(image) = &image {
        let drawn = rasterfx::contour_counts();
        let drawn = (drawn.0 - contours.0, drawn.1 - contours.1);
        if drawn != (0, 0) {
            budget.contours.push((rasterfx::image_keys(image), drawn));
        }
    }
    // Images that weren't made take nothing from the budget.
    let unmade = images.saturating_sub(image.as_ref().map_or(0, rasterfx::images_made));
    budget.images += unmade;
    budget.pixels += pixels * u64::from(unmade);
    // Rendered alone, over nothing, the shadows and glows can't blend with the art below the
    // object, so the image does, as the canvas draws them.
    let mut modes = fx.iter().filter(|fx| effects::paints_with_mode(fx)).filter_map(effects::RasterFx::mode);
    if let Some(image) = image.as_mut() {
        let own = if below { None } else { Some(rasterfx::item_image_blend(n)) };
        if let Some(blend) = own.filter(|blend| *blend != Default::default()) {
            image.blend = blend;
        } else if !below {
            image.blend = rasterfx::row_blend(n).unwrap_or(image.blend);
            budget.blends_lost |= rasterfx::image_loses_blend(n) || rasterfx::members_lose_blend(d, n);
        } else if let Some(mode) = modes.next() {
            if modes.all(|m| m == mode) {
                image.blend = mode;
            } else {
                // One of the modes at least is not Normal. An object that isolates its blending blends
                // the image within itself.
                budget.blends_lost |= !n.isolate;
            }
        }
    }
    Ok(image.map(|image| (image, below)))
}

/// The most images of raster effects one Expand Appearance makes.
const MAX_RASTER_IMAGES: u32 = 1_024;

/// The most pixels the images of raster effects one Expand Appearance makes hold in all.
const MAX_RASTER_PIXELS: u64 = 256_000_000;

/// The note when objects keep their raster effects because their images would take an Expand
/// Appearance past [`MAX_RASTER_IMAGES`] or [`MAX_RASTER_PIXELS`].
pub(crate) const RASTER_EFFECTS_LEFT: &str =
    "some raster effects were not made into images: they would take more than 1,024 images or 256 megapixels in all";
/// The warning for objects skipped by Expand Appearance because a stroke can't be outlined.
pub(crate) const STROKES_LEFT: &str = "Expand Appearance left some objects as they were because a stroke is too complex to outline";
/// Expand Appearance's error when nothing expands because a stroke can't be outlined.
pub(super) const STROKE_TOO_COMPLEX: &str = "Expand Appearance: the stroke is too complex to outline";
/// The warning for objects skipped because a nested pattern could not be rendered.
pub(crate) const PATTERNS_LEFT: &str =
    "Expand Appearance left some objects as they were because the pattern nesting limit prevented a complete render";
pub(super) const PATTERN_NESTING_LIMIT: &str = "Expand Appearance: the pattern nesting limit prevented a complete render";
/// The warning for objects skipped because a geometry effect could not be applied in full.
pub(crate) const EFFECTS_LEFT: &str = "Expand Appearance left some objects as they were because a geometry effect could not be applied in full";
/// Expand Appearance's error when nothing expands because a geometry effect could not be applied in full.
pub const EFFECT_INCOMPLETE: &str = "Expand Appearance: a geometry effect could not be applied in full";
/// The warning when Expand Appearance leaves objects to keep the faces of a surrounding 3D effect,
/// and its error when nothing else expands.
pub(super) const FACES_LEFT: &str =
    "Expand Appearance left some objects as they were because expanding them would change what a 3D effect around them draws";
/// The warning when Expand Appearance leaves objects because a surrounding Pathfinder or Vector Bevel
/// effect would draw something else from their art, and its error when nothing else expands.
pub(super) const SHAPES_LEFT: &str =
    "Expand Appearance left some objects as they were because expanding them would change what a Pathfinder or Vector Bevel effect around them draws";

/// An image that would exceed the raster budget or a partial expansion that must be discarded.
#[derive(Debug)]
struct OverBudget;

/// What one Expand Appearance has left of [`MAX_RASTER_IMAGES`] and [`MAX_RASTER_PIXELS`], and the
/// objects it left as they are because of those limits, a failed stroke outline, a pattern
/// that could not be rendered, or a geometry effect that could not be applied in full.
#[derive(Clone)]
pub(crate) struct RasterBudget {
    images: u32,
    pixels: u64,
    /// The objects that expansions may still make, starting from
    /// [`vectorcraft_doc::live::max_generated`]. An object whose expansion makes more stays as it is.
    /// What is made and then discarded stays counted, except the paint of a clipping path that expands
    /// once to check it. While an expansion that takes from them is running, its placement limit holds
    /// what is left ([`Self::room`]).
    objects_left: usize,
    /// Whether an expansion that takes from [`Self::objects_left`] is running
    /// ([`Self::within_object_limit`]).
    counting_objects: bool,
    /// How many expansions made more objects than were left.
    refusals: usize,
    /// The objects left as they are because of that ([`Self::note_refused`]).
    refused: HashSet<NodeId>,
    /// The rendering that art may still take, discarded art included. `None`: no such limit.
    pub(crate) renders: Option<Renders>,
    pub(crate) left: usize,
    /// Objects left as they are because a stroke was too complex to outline.
    pub(crate) strokes_left: usize,
    pub(crate) patterns_left: usize,
    /// Objects left as they are because a geometry effect could not be applied in full.
    pub(crate) effects_left: usize,
    /// Whether an expanded image loses a blend mode against the art behind it ([`rasterfx::loses_blend`]).
    pub(crate) blends_lost: bool,
    /// Whether the outline limit drops the text wrap options of an expanded object
    /// ([`Node::take_text_wrap`]).
    pub(crate) wrap_dropped: bool,
    /// The keys of the images made of raster effects that drew a contour gradient with its first stop
    /// or at a lower resolution, with how many of each they drew ([`rasterfx::contour_counts`]).
    contours: Vec<(BTreeSet<String>, (usize, usize))>,
    /// Whether the objects around the one that is expanding, or the page, make it an element of a knockout
    /// group.
    knocked_out: bool,
    /// How many times the resources of placed files joined the document ([`join_file_resources`]). Art
    /// made then can use brushes that the document's library got with them.
    files_joined: usize,
    /// Whether a blend in the resources that joined stayed live, so that its Transform effects take new
    /// random values.
    pub(crate) random_blend_refused: bool,
    /// The names that art of the placed files so far gives for resources they lack. The document gets the
    /// expanded members of a group only once all of them are made.
    names_in_art: super::place::adopt::NamesInArt,
}

/// The images that may still be rendered or recolored, and their pixels: those of raster effects, the
/// samples of Vector Halftone and the images that color adjustments recolor. Discarding what was made
/// of them gives nothing back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Renders {
    pub(crate) images: u32,
    pub(crate) pixels: u64,
    /// Whether an image was refused.
    pub(crate) refused: bool,
}

/// What expansions may still make: [`RasterBudget`]'s images, their pixels, and the objects of effects.
#[derive(Clone, Copy)]
struct Room {
    images: u32,
    pixels: u64,
    objects: usize,
}

impl Room {
    /// Combine each count of `self` with the same one of `other`.
    fn with(self, other: Self, images: fn(u32, u32) -> u32, pixels: fn(u64, u64) -> u64, objects: fn(usize, usize) -> usize) -> Self {
        Self { images: images(self.images, other.images), pixels: pixels(self.pixels, other.pixels), objects: objects(self.objects, other.objects) }
    }

    /// What `self` has more than `other`, 0 where it has less.
    fn past(self, other: Self) -> Self {
        self.with(other, u32::saturating_sub, u64::saturating_sub, usize::saturating_sub)
    }

    fn min(self, other: Self) -> Self {
        self.with(other, u32::min, u64::min, usize::min)
    }

    fn plus(self, other: Self) -> Self {
        self.with(other, u32::saturating_add, u64::saturating_add, usize::saturating_add)
    }
}

/// Charge unreserved objects in the art, excluding the opacity mask retained from `n`.
fn counted_art(n: &Node, make: impl FnOnce() -> Option<Node>) -> Option<Node> {
    vectorcraft_doc::live::charging_unreserved(make, |art| {
        art.as_ref().map_or(0, |art| {
            let mask = n.extras().mask.as_ref().map_or(0, |m| m.art.count_with_masks());
            art.count_with_masks().saturating_sub(mask)
        })
    })
    .flatten()
}

impl RasterBudget {
    fn room(&self) -> Room {
        let objects = if self.counting_objects { vectorcraft_doc::live::placement_unspent() } else { self.objects_left };
        Room { images: self.images, pixels: self.pixels, objects }
    }

    fn set_room(&mut self, room: Room) {
        (self.images, self.pixels) = (room.images, room.pixels);
        self.set_objects_left(room.objects);
    }

    /// Set how many objects expansions may still make, the one running included.
    fn set_objects_left(&mut self, objects: usize) {
        if self.counting_objects {
            vectorcraft_doc::live::set_placement_left(objects);
        } else {
            self.objects_left = objects;
        }
    }

    pub(crate) fn new() -> Self {
        Self {
            images: MAX_RASTER_IMAGES,
            pixels: MAX_RASTER_PIXELS,
            objects_left: vectorcraft_doc::live::max_generated(),
            counting_objects: false,
            refusals: 0,
            refused: HashSet::new(),
            renders: None,
            left: 0,
            strokes_left: 0,
            patterns_left: 0,
            effects_left: 0,
            blends_lost: false,
            wrap_dropped: false,
            contours: vec![],
            knocked_out: false,
            files_joined: 0,
            random_blend_refused: false,
            names_in_art: Default::default(),
        }
    }

    /// `expand` with [`Self::knocked_out`] set to `knocked_out`.
    fn with_knockout<T>(&mut self, knocked_out: bool, expand: impl FnOnce(&mut Self) -> T) -> T {
        let enclosing = std::mem::replace(&mut self.knocked_out, knocked_out);
        let made = expand(self);
        self.knocked_out = enclosing;
        made
    }

    /// Object `id` stays as it is. When effects made too many objects since [`Self::refusals`] was
    /// `before`, that is why, and Expand keeps the fills and strokes in it too.
    fn note_refused(&mut self, id: NodeId, before: usize) {
        if self.refusals > before {
            self.refused.insert(id);
        }
    }

    /// Go back to `before` for expansions that are discarded, but for what they rendered.
    pub(crate) fn discard_to(&mut self, before: Self) {
        *self = Self { renders: self.renders, ..before };
    }

    /// Take `images` with `pixels` in all from [`Self::renders`] before they are made. False when they
    /// would go past what is left.
    fn render(&mut self, images: u32, pixels: u64) -> bool {
        let Some(renders) = &mut self.renders else { return true };
        let (Some(images), Some(pixels)) = (renders.images.checked_sub(images), renders.pixels.checked_sub(pixels)) else {
            renders.refused = true;
            return false;
        };
        (renders.images, renders.pixels) = (images, pixels);
        true
    }

    /// Whether [`Self::renders`] had no room for an image since its `refused` was last cleared.
    pub(crate) fn render_refused(&self) -> bool {
        self.renders.is_some_and(|renders| renders.refused)
    }

    /// How many contour gradients were drawn with their first stop, and at a lower resolution, for
    /// the images with keys in `left_out`, but for those of which an image in `shown` remains.
    pub(crate) fn contours_left_out(&self, left_out: &BTreeSet<String>, shown: &BTreeSet<String>) -> (usize, usize) {
        let gone = self.contours.iter().filter(|(keys, _)| !keys.is_disjoint(left_out) && keys.is_disjoint(shown));
        gone.fold((0, 0), |sum, (_, drawn)| (sum.0 + drawn.0, sum.1 + drawn.1))
    }

    fn left_counts(&self) -> (usize, usize, usize, usize) {
        (self.left, self.strokes_left, self.patterns_left, self.effects_left)
    }

    /// Count the unchanged parent once per reason in place of its discarded pieces.
    fn leave_parent(&mut self, (raster, strokes, patterns, geometry): (usize, usize, usize, usize)) {
        self.left = raster + usize::from(self.left > raster);
        self.strokes_left = strokes + usize::from(self.strokes_left > strokes);
        self.patterns_left = patterns + usize::from(self.patterns_left > patterns);
        self.effects_left = geometry + usize::from(self.effects_left > geometry);
    }

    /// Evaluate an expansion that may apply geometry effects, bake live outlines or render pattern
    /// tiles. `None`, with the object counted once for each reason, when one of them is incomplete.
    /// Effects that make more objects than [`Self::objects_left`] are incomplete.
    fn try_complete<T>(&mut self, evaluate: impl FnOnce(&mut Self) -> T) -> Option<T> {
        let before = vectorcraft_render::strict_pattern_nesting_failures();
        let mut whole = true;
        let result = effects::try_live_outlines(|| {
            let result = effects::try_whole_effects(|| self.within_object_limit(evaluate)).ok().flatten();
            whole = result.is_some();
            result
        });
        let incomplete_pattern = vectorcraft_render::strict_pattern_nesting_failures() != before;
        self.strokes_left += usize::from(result.is_err());
        self.patterns_left += usize::from(incomplete_pattern);
        self.effects_left += usize::from(!whole);
        result.ok().flatten().filter(|_| !incomplete_pattern)
    }

    /// `evaluate`, taking the objects that its effects make from [`Self::objects_left`]. `None` once
    /// they are more than that, or once effects would make more copies in paths on the way than
    /// [`with_placement_work_limiting_copies`](vectorcraft_doc::live::with_placement_work_limiting_copies)
    /// allows. An evaluation inside another one takes from the same objects.
    fn within_object_limit<T>(&mut self, evaluate: impl FnOnce(&mut Self) -> T) -> Option<T> {
        use vectorcraft_doc::live::{reserve_placement_work, with_placement_work_limiting_copies};

        if self.counting_objects {
            let art = evaluate(self);
            let fits = reserve_placement_work(|| 0);
            self.refusals += usize::from(!fits);
            return fits.then_some(art);
        }
        self.counting_objects = true;
        let mut left = self.objects_left;
        let made = with_placement_work_limiting_copies(&mut left, || (evaluate(self), 0));
        (self.objects_left, self.counting_objects) = (left, false);
        self.refusals += usize::from(made.is_none());
        made.map(|(art, _)| art)
    }

    /// Evaluate art that samples or recolors images within the remaining render budget.
    fn try_render<T>(&mut self, evaluate: impl FnOnce() -> T) -> Option<T> {
        self.try_complete(|raster| raster.with_render_allowance(evaluate)).and_then(std::result::Result::ok)
    }

    /// Charge nested image work and count one object when a render refuses an image.
    fn with_render_allowance<T>(&mut self, evaluate: impl FnOnce() -> T) -> std::result::Result<T, OverBudget> {
        use effects::render_allowance::{Allowance, with_allowance};

        let Some(Renders { images, pixels, refused }) = self.renders else { return Ok(evaluate()) };
        let (art, Allowance { images, pixels, refused }) = with_allowance(Allowance { images, pixels, refused }, evaluate);
        self.renders = Some(Renders { images, pixels, refused });
        if refused {
            self.left += 1;
            return Err(OverBudget);
        }
        Ok(art)
    }

    /// Take an object's `images` of `pixels` each ([`rasterfx::raster_images`],
    /// [`rasterfx::raster_pixels`]) before they are made; `Err`, with the object counted in `left`,
    /// when they would go past what is left or past [`Self::renders`].
    fn take(&mut self, images: u32, pixels: u64) -> std::result::Result<(), OverBudget> {
        let pixels = pixels.saturating_mul(u64::from(images));
        if images > self.images || pixels > self.pixels || (pixels != 0 && !self.render(images, pixels)) {
            self.left += 1;
            return Err(OverBudget);
        }
        self.images -= images;
        self.pixels -= pixels;
        Ok(())
    }
}

/// Keep protected artwork through appearance expansion and remember the final ID
/// candidates for linked sampled symbols, including copies that are renumbered again.
#[derive(Clone, Default)]
struct AppearanceSkip {
    other: HashSet<NodeId>,
    sampled: HashSet<NodeId>,
    /// Linked sampled symbols that add nothing to a clipping region. Only their ids are followed:
    /// the clipping path that holds them expands, and they stay instances in it.
    sampled_in_clip: HashSet<NodeId>,
    sampled_copies: Vec<NodeId>,
    /// Is this a trial of a clipping path's paint alone, which is undone?
    clip_trial: bool,
    /// Budget remaining when a trial reaches each skipped member.
    clip_trial_remaining: HashMap<NodeId, Room>,
    /// Raster capacity and objects reserved for clipping paint while its clipped members expand.
    clip_reservations: HashMap<NodeId, Room>,
    /// IDs of each separated clipping region being checked for wrap loss.
    clip_regions: Vec<HashSet<NodeId>>,
    /// The symbols whose instances with color adjustments are being expanded, the outermost first.
    adjusted_symbols: Vec<String>,
}

impl AppearanceSkip {
    fn contains(&self, id: &NodeId) -> bool {
        self.other.contains(id) || self.sampled.contains(id)
    }

    /// Does `n` stay as it is? A sampled symbol does while it is an instance: the art that a group's
    /// effects make of it has its id, and expands.
    fn keeps(&self, n: &Node) -> bool {
        self.other.contains(&n.id) || matches!(n.kind, NodeKind::SymbolInstance { .. }) && self.sampled.contains(&n.id)
    }

    fn copied(&mut self, old: NodeId, new: NodeId) {
        for ids in &mut self.clip_regions {
            if ids.contains(&old) {
                ids.insert(new);
            }
        }
        if self.sampled.contains(&old) {
            self.sampled.insert(new);
            self.sampled_copies.push(new);
        } else if self.sampled_in_clip.contains(&old) {
            self.sampled_in_clip.insert(new);
            self.sampled_copies.push(new);
        } else if self.other.contains(&old) {
            self.other.insert(new);
        }
    }
}

/// Expand the pieces of `m`, evaluated from the object of the same id. Expand its own fills
/// and strokes, or every member when `all` is set. The clipping path around an image paints
/// nothing and stays as it is: expanded, it would leave no region to clip to. Expand repeated
/// members with a random Transform effect before renumbering so they keep their seeds for
/// evaluation. Return those members' expansion results by their new ids.
/// With `splits`, its own fill and stroke shadows and outer glows become images. Return an
/// error when those pieces cannot finish expanding, or when a partially expanded member
/// still holds a random Transform effect that renumbering would give a different seed. The hidden
/// fills and strokes that were in `m` to place its Crop Marks are left out. A group in `m` whose effects
/// are still live keeps the copy whose bounds they use ([`effects::remove_measured_groups`]).
/// [`RasterBudget::knocked_out`] tells whether the members of `m` knock each other out.
fn expand_pieces(
    d: &mut Document,
    m: &mut Node,
    (all, splits): (bool, bool),
    brushes: &[vectorcraft_brush::Brush],
    skip: &mut AppearanceSkip,
    stroke_art: effects::StrokeArt,
    raster: &mut RasterBudget,
) -> std::result::Result<std::collections::HashMap<NodeId, Vec<Listed>>, OverBudget> {
    effects::remove_measured_paint(m);
    let id = m.id;
    let mut seen = std::collections::HashSet::from([id]);
    let mut expanded = std::collections::HashMap::new();
    let clip = m.clipping_path_index().filter(|_| all);
    for (i, c) in m.children_mut().into_iter().flatten().enumerate() {
        // A layer's ruler guides are not art: they keep their ids and expand to nothing.
        if c.is_ruler_guide() {
            continue;
        }
        let piece = c;
        let c = Arc::make_mut(piece);
        let mut listed = None;
        let own = !all && c.id == id;
        if all || own {
            if clip != Some(i) {
                effects::expand_art(d, c, raster.knocked_out, stroke_art);
            }
        } else if has_seeded(c) && repeats_an_id(c, &seen) {
            let left = raster.left_counts();
            let expanded = expand_in_place(d, c, brushes, skip, raster);
            if raster.left_counts() != left && has_seeded(c) {
                return Err(OverBudget);
            }
            listed = Some(expanded);
        }
        fresh_ids_listed(d, c, &mut seen, listed.as_deref_mut().unwrap_or_default(), skip);
        // The shadows of its own fills and strokes become images ([`rasterfx::split_at`]).
        let mut casts = false;
        if own && splits {
            c.walk(&mut |n| casts |= !rasterfx::raster_fx(n).is_empty());
        }
        if casts {
            let left = raster.left_counts();
            expand_raster_piece(d, piece, brushes, skip, raster);
            if raster.left_counts() != left {
                return Err(OverBudget);
            }
            listed = Some(vec![]);
        }
        if let Some(listed) = listed {
            expanded.insert(piece.id, listed);
        }
    }
    Ok(expanded)
}

/// `m`, the art a 3D effect or fills and strokes with shadows and outer glows
/// ([`rasterfx::split_at`]) expanded into, with each object in it that has effects of its own (a
/// shadow blurred by the light's Softness) or raster effects on a fill or stroke expanded as
/// Expand Appearance expands it on its own: a blurred shadow becomes an image. Groups in `m`
/// without effects that hold such an object are looked into; the rest are left as they are, with
/// the symbol instances that [`expand_nested_instances`] left live. The objects `skip` lists are
/// not expanded.
fn expand_raster_pieces(
    d: &mut Document,
    mut m: Node,
    brushes: &[vectorcraft_brush::Brush],
    skip: &mut AppearanceSkip,
    raster: &mut RasterBudget,
) -> Node {
    let source = vectorcraft_doc::live::envelope_source(&m);
    let enclosing = raster.knocked_out;
    raster.knocked_out = m.knocks_out(enclosing);
    for c in m.children_mut().into_iter().flatten() {
        expand_raster_piece(d, c, brushes, skip, raster);
    }
    raster.knocked_out = enclosing;
    vectorcraft_doc::live::keep_envelope_source(&mut m, source);
    m
}

/// [`expand_raster_pieces`] of one object.
fn expand_raster_piece(
    d: &mut Document,
    c: &mut Arc<Node>,
    brushes: &[vectorcraft_brush::Brush],
    skip: &mut AppearanceSkip,
    raster: &mut RasterBudget,
) {
    let has_effects = |n: &Node| !n.appearance.effects.is_empty() || !rasterfx::raster_fx(n).is_empty();
    if matches!(c.kind, NodeKind::SymbolInstance { .. }) {
        return;
    }
    if has_effects(c) {
        if let Some(e) = expanded_node(d, (**c).clone(), brushes, skip, &mut vec![], raster) {
            *c = Arc::new(e);
        }
    } else if c.children().is_some() {
        let mut holds = false;
        c.walk(&mut |n| holds |= has_effects(n));
        if holds {
            *c = Arc::new(expand_raster_pieces(d, (**c).clone(), brushes, skip, raster));
        }
    }
}

/// Replace each symbol instance in `m`, art an instance placed (`depth` instances deep), whose
/// active fill or stroke has a geometry or raster effect ([`effects::has_item_geometry`],
/// [`effects::has_instance_row_raster`]) by its art ([`expanded_instance`]), and the instances in
/// that art in turn, so [`expand_pieces`] bakes their effects with the rest. Sets `splits` when
/// copies in that art keep the raster effects of their fills and strokes
/// ([`rasterfx::split_at`]), for [`expand_raster_pieces`].
fn expand_nested_instances(d: &mut Document, m: &mut Node, depth: usize, budget: &mut u64, splits: &mut bool, raster: &mut RasterBudget) {
    let source = vectorcraft_doc::live::envelope_source(m);
    let enclosing = raster.knocked_out;
    raster.knocked_out = m.knocks_out(enclosing);
    for c in m.children_mut().into_iter().flatten() {
        if !matches!(c.kind, NodeKind::SymbolInstance { .. }) {
            if c.children().is_some() {
                expand_nested_instances(d, Arc::make_mut(c), depth, budget, splits, raster);
            }
            continue;
        }
        if let Some(a) = expanded_instance(d, c, depth, budget, splits, raster) {
            *c = Arc::new(a);
        }
    }
    raster.knocked_out = enclosing;
    vectorcraft_doc::live::keep_envelope_source(m, source);
}

/// Symbol instance `c`, art an instance placed (`depth` instances deep), as art: the raster
/// effects of its active fill or stroke an embedded image ([`raster_image`]) that replaces the art
/// (blur, feather, inner glow) or goes below it (shadows, outer glows), and its art as
/// [`effects::expand_outlined`] makes it without them, or as [`effects::instance_as_art`] does when
/// it has no geometry effect, with the instances in that art expanded in turn. `None`, the instance
/// staying as it is, when its active fill and stroke have no such effect, it is more than
/// [`vectorcraft_doc::depth::MAX_DEPTH`] instances deep, its symbol is missing, or its art would
/// take the objects placed so far past `budget`, the image of its raster effects would take
/// `raster` past its limits, or resources of a placed file that its art uses can't join `d`. When the
/// image of its raster effects can't be made, they stay on the art its geometry effects make, and
/// without one it stays as it is.
fn expanded_instance(d: &mut Document, c: &Node, depth: usize, budget: &mut u64, splits: &mut bool, raster: &mut RasterBudget) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &c.kind else { return None };
    let has_raster = effects::has_instance_row_raster(c);
    if depth >= vectorcraft_doc::depth::MAX_DEPTH || !(has_raster || effects::has_item_geometry(c)) {
        return None;
    }
    let sym = d.symbols.iter().find(|s| s.name == *symbol)?;
    let count = sym.art.count() as u64;
    if count > *budget {
        return None;
    }
    let art = vectorcraft_render::instance_art(&sym.art, c);
    let row = rasterfx::split_at(d, c);
    let before = has_raster.then(|| Unexpanded::of(d, effects::shows_placed_document(&d.symbol_boxes(), c), true, raster));
    let image = if has_raster { raster_image(d, c, row, false, raster).ok()? } else { None };
    *budget -= count;
    let mut v = c.clone();
    if image.is_some() {
        rasterfx::strip_raster_below(&mut v, row);
    }
    let below = match image {
        Some((image, false)) => return Some(rasterfx::replace_with_image(v, image)),
        Some((image, true)) => Some(image),
        None => None,
    };
    let evaluate = |d: &Document| {
        effects::drawing_three_d_members(false, || {
            effects::expand_outlined(Some(d), &v, Some(&art))
                .or_else(|| if below.is_some() { effects::instance_as_art(Some(d), &v, Some(&art)) } else { None })
        })
    };
    let Ok(art) = art_with_file_resources(d, &v, None, raster, &evaluate) else {
        // The instance stays as it is, so the image made for it leaves the document, and what the image lost
        // is not reported.
        if let Some(before) = before {
            before.restore(d, raster);
        }
        return None;
    };
    let mut a = art?;
    *splits |= row < c.appearance.items.len();
    keep_one_element(&mut a, false, raster.knocked_out);
    expand_nested_instances(d, &mut a, depth + 1, budget, splits, raster);
    if let Some(image) = below {
        rasterfx::lay_below(d, &mut a, vec![image], raster.knocked_out);
    }
    Some(a)
}

/// Does `n` hold an id of `seen`, or one id twice: does [`effects::fresh_ids`] give it new ids?
fn repeats_an_id(n: &Node, seen: &std::collections::HashSet<NodeId>) -> bool {
    let mut ids = std::collections::HashSet::new();
    let mut repeats = false;
    n.walk(&mut |c| repeats |= seen.contains(&c.id) || !ids.insert(c.id));
    repeats
}

/// An object whose appearance expanded: its id, and its place in the walk ([`Node::walk`]) of the
/// art it was listed in. Art evaluated from an object can hold one id more than once, and the place
/// tells which of those nodes it is.
type Listed = (NodeId, usize);

/// [`expanded_node`] of `c` in place. Returns what the expansion lists, by places in the walk of `c`.
fn expand_in_place(
    d: &mut Document,
    c: &mut Node,
    brushes: &[vectorcraft_brush::Brush],
    skip: &mut AppearanceSkip,
    raster: &mut RasterBudget,
) -> Vec<Listed> {
    let mut listed = vec![];
    if let Some(e) = expanded_node(d, c.clone(), brushes, skip, &mut listed, raster) {
        *c = e;
    }
    listed
}

/// [`effects::fresh_ids`] on `c`, with each of `listed` (places in the walk of `c`) given the new
/// id of the node at its place. Follow protected artwork through the same ID changes.
fn fresh_ids_listed(d: &mut Document, c: &mut Node, seen: &mut HashSet<NodeId>, listed: &mut [Listed], skip: &mut AppearanceSkip) {
    // Only linked sampled symbols in opacity masks get new IDs; other mask art keeps its effect seeds.
    let mut renamed = vec![];
    let sampled = (!skip.sampled.is_empty()).then_some(&skip.sampled);
    effects::fresh_ids_with(d, c, seen, sampled, &mut |old, new| renamed.push((old, new)));
    for (old, new) in renamed {
        skip.copied(old, new);
    }
    if listed.is_empty() {
        return;
    }
    let mut ids = vec![];
    c.walk(&mut |n| ids.push(n.id));
    for (id, at) in listed {
        if let Some(new) = ids.get(*at) {
            *id = *new;
        }
    }
}

/// Expand Appearance of `id` (and, recursively, of a group's or layer's members): every fill and
/// stroke becomes an object of its own (a stroke a path stroked by it alone, brushes as their art),
/// geometry effects are baked, raster effects become an embedded image, and the object keeps its
/// transparency. An object stays as it is, with what is inside it, if its raster effects' image
/// would take `raster` past its limits, a stroke is too complex to outline or a geometry effect
/// could not be applied in full.
pub(crate) fn expand_node(d: &mut Document, id: NodeId, brushes: &[vectorcraft_brush::Brush], out: &mut Vec<NodeId>, raster: &mut RasterBudget) {
    expand_node_except(d, id, brushes, (None, &mut AppearanceSkip::default()), out, raster);
}

/// Expand the appearance of the paths, compound paths and compound shapes in the layers and in their
/// opacity masks that have a visible stroke painted with one of the brushes `names`
/// ([`expand_node`]). The members that a blend, repeat, envelope, Intertwine group, Shaper group,
/// Live Paint group, graph, dimension or Objects on Path group makes its art from stay as they are,
/// and so do the members of a group or layer with fills, strokes or geometry effects of its own,
/// clipping paths and type. An error when one of the objects can't be expanded in full. Returns
/// whether an object lost its text wrap options to a limit ([`expanded_node`], [`fit_made_wraps`]).
pub(super) fn expand_brush_strokes(d: &mut Document, names: &[String]) -> Result<bool> {
    let before = d.clone();
    let brushes = vectorcraft_brush::library(d);
    let mut raster = RasterBudget::new();
    let mut expanded = vec![];
    let colorized_ok = super::paint::check_colorized(d).is_ok();
    expand_brushed_art(d, names, &brushes, &mut expanded, &mut raster)?;
    let reason = if raster.strokes_left > 0 {
        "a stroke is too complex to outline"
    } else if raster.patterns_left > 0 {
        "the pattern nesting limit prevented a complete render"
    } else if raster.effects_left > 0 {
        "a geometry effect could not be applied in full"
    } else if raster.left > 0 {
        "the images of raster effects would take too much memory"
    } else {
        super::paint::check_colorized_kept(colorized_ok, d).map_err(|e| bad("Expand Strokes", e))?;
        let ((), fitted) = with_dropped(|| fit_made_wraps(&before, d, expanded))?;
        return Ok(raster.wrap_dropped || fitted);
    };
    Err(EngineError::Other(format!("Expand Strokes: {reason}")))
}

/// [`expand_brush_strokes`] of the layers of `d`, their opacity masks first. `out` gets the objects whose
/// appearance expands.
fn expand_brushed_art(
    d: &mut Document,
    names: &[String],
    brushes: &[vectorcraft_brush::Brush],
    out: &mut Vec<NodeId>,
    raster: &mut RasterBudget,
) -> Result<()> {
    let (mut objects, mut masked) = (vec![], vec![]);
    d.layers.iter().for_each(|n| find_brushed(n, names, &mut objects, &mut masked));
    for id in masked {
        let Some(art) = d.node(id).and_then(|n| n.extras().mask.as_ref()).map(|m| m.art.clone()) else { continue };
        // Expansion finds an object by its place in the layers, so the mask's art takes theirs meanwhile.
        let layers = std::mem::replace(&mut d.layers, vec![art]);
        d.drop_lookup_cache();
        // This art takes no part in a page that is a knockout group.
        let page_knockout = std::mem::take(&mut d.page_knockout);
        let done = expand_brushed_art(d, names, brushes, out, raster);
        d.page_knockout = page_knockout;
        let art = std::mem::replace(&mut d.layers, layers).pop();
        d.drop_lookup_cache();
        done?;
        if let Some(art) = art
            && let Some(n) = d.node_mut(id)
            && let Some(mask) = n.extras_mut().mask.as_mut()
        {
            mask.art = art;
        }
    }
    if vectorcraft_plugins::safe_mode::active() {
        let mut seen = HashSet::new();
        if objects.iter().any(|id| target_holds_plugin_effect(d, *id, &mut seen, &HashSet::new())) {
            return Err(EngineError::Other("Expand Strokes: a plug-in effect can't be expanded in Safe Mode".into()));
        }
    }
    for id in objects {
        // The image of a raster effect holds nothing of a hidden object, so it is shown meanwhile.
        let hidden = d.node(id).is_some_and(|n| !n.visible);
        if hidden && let Some(n) = d.node_mut(id) {
            n.visible = true;
        }
        expand_node(d, id, brushes, out, raster);
        if hidden && let Some(n) = d.node_mut(id) {
            n.visible = false;
        }
    }
    Ok(())
}

/// The objects under `n` that [`expand_brush_strokes`] expands, and those whose opacity mask's art
/// holds a brushed stroke. A compound path or compound shape stands for its members.
fn find_brushed(n: &Node, names: &[String], objects: &mut Vec<NodeId>, masked: &mut Vec<NodeId>) {
    let brushed = |n: &Node| {
        n.appearance.items.iter().any(|item| {
            matches!(item, vectorcraft_doc::AppearanceItem::Stroke(st) if st.brush.as_ref().is_some_and(|b| names.contains(b)))
                && effects::paints(item)
        })
    };
    if let Some(mask) = &n.extras().mask {
        let mut holds = false;
        vectorcraft_doc::swatches::walk_with_masks(&mask.art, &mut |m| holds |= brushed(m));
        if holds {
            masked.push(n.id);
        }
    }
    if super::owns_members_appearance(n) || matches!(n.kind, NodeKind::Path { guide: false, .. }) {
        if brushed(n) {
            objects.push(n.id);
        }
        return;
    }
    let e = n.extras();
    let redrawn = e.shaper.is_some() || e.graph.is_some() || e.dimension.is_some() || e.objects_on_path.is_some();
    // Fills, strokes and geometry effects of a group or layer take every piece of brush art as one
    // more shape among its members.
    let shaped = !n.appearance.items.is_empty() || effects::has_geometry(&n.appearance.effects);
    if !is_container(n) || redrawn || shaped || vectorcraft_tools::builder::is_live_paint(n) {
        return;
    }
    // Brush art in place of a clipping path would clip to its own shape.
    let clips = usize::from(n.clips());
    n.children_over_clipping_path().skip(clips).for_each(|c| find_brushed(c, names, objects, masked));
}

/// [`expand_node`], leaving the objects `skip` lists, and what they hold, as they are. A geometry
/// effect of a group or layer around one still reshapes it with the rest of its members, and the
/// copies of it that such an effect makes are left as they are too. A clipping path expands in its
/// clip group ([`clip_place`]), which gets the art of what it paints; the art it clips and the clip
/// group's own appearance stay as they are. `before`: see [`expand_as_drawn`].
fn expand_node_except(
    d: &mut Document,
    id: NodeId,
    brushes: &[vectorcraft_brush::Brush],
    (before, skip): (Option<&DrawnFills>, &mut AppearanceSkip),
    out: &mut Vec<NodeId>,
    raster: &mut RasterBudget,
) {
    let Some(n) = d.node(id).cloned() else { return };
    // An operation around the object takes the shapes from its art that it took from it live.
    let _marks = super::intertwine::marks_around(d, id);
    let _shapes = effects::TypeOnOnePath::under_ancestors_of(d, id);
    let _copies = effects::JoinedCopies::under_ancestors_of(d, id);
    let next = d.peek_next_id();
    let document_before = can_be_refused(d, &n).then(|| d.clone());
    let budget = (raster.images, raster.pixels, raster.blends_lost, raster.wrap_dropped, raster.random_blend_refused);
    let names_in_art = raster.names_in_art.clone();
    let left = raster.left_counts();
    let mut listed = vec![];
    let place = clip_place(d, id);
    // A clipping path expands with its clip group.
    let expanding = if let Some(ClipPlace::Clips(group)) = place { group } else { id };
    raster.knocked_out = super::live::in_knockout_group(d, expanding);
    let (at, m) = match place {
        Some(ClipPlace::Clips(group)) => (group, expanded_clip_alone(d, group, brushes, skip, &mut listed, raster)),
        Some(ClipPlace::Inside) => {
            let m = if clip_member_expandable(&n, &|id| skip.contains(id)) {
                let mut n = n;
                if d.parent_of(id).and_then(|parent| d.node(parent)).is_some_and(|p| matches!(p.kind, NodeKind::Compound { .. })) {
                    // Compound members clip by their shape, ignoring their own fill and stroke effects.
                    for item in &mut n.appearance.items {
                        item.effects_mut().clear();
                    }
                }
                let refusals = raster.refusals;
                let Some(m) = raster.try_complete(|_| effects::expanded_clip(&n)) else {
                    raster.note_refused(id, refusals);
                    return;
                };
                raster.wrap_dropped |= m.as_ref().is_some_and(|m| clip_lost_wrap(&n, [m], None));
                let mut m = m.unwrap_or(n);
                fresh_ids_listed(d, &mut m, &mut HashSet::new(), &mut [], skip);
                listed.push((id, 0));
                Some(m)
            } else {
                None
            };
            (id, m)
        }
        None => {
            let m = expand_as_drawn(d, n, before, skip, |d, n, skip| expanded_node(d, n, brushes, skip, &mut listed, raster));
            if d.setup.dont_fill_open_paths
                && let Some(m) = &m
            {
                // An object put back as it was took the place of the art listed for it.
                let mut ids = HashSet::new();
                m.walk(&mut |c| {
                    ids.insert(c.id);
                });
                listed.retain(|(id, _)| ids.contains(id));
            }
            (id, m)
        }
    };
    if let Some(mut m) = m {
        // The effects of the groups that expand have run, and a group that stays live measures itself.
        effects::remove_measured_groups(&mut m);
        // Art made from type takes its emoji's pixels into the document.
        d.adopt_pixels(&mut m);
        // Bent type that becomes one object repeats its group's id on the path in it.
        if effects::settle_object_pieces(d, &mut m, super::flatten::in_clipping_path(d, at)) {
            fresh_ids_listed(d, &mut m, &mut HashSet::new(), &mut [], skip);
        }
        // The Pathfinder effects that are left tell where the copies of raised members stay marked.
        effects::settle_raised_copies(&mut m);
        let refusals = raster.refusals;
        if !settle_expanded_ids(d, &mut m, (at, next), &mut listed, skip, raster) {
            if let Some(before) = document_before {
                // `skip` can list the ids given out since.
                restore_document(d, before);
                raster.names_in_art = names_in_art;
            }
            (raster.images, raster.pixels, raster.blends_lost, raster.wrap_dropped, raster.random_blend_refused) = budget;
            raster.effects_left += 1;
            raster.leave_parent(left);
            // The blend's own limit or a shortage of ids can also leave the object whole.
            raster.refusals += usize::from(raster.refusals == refusals);
            raster.note_refused(at, refusals);
            return;
        }
        // A layer that this copy shares copies its members when one of them changes.
        drop(document_before);
        if let Some(slot) = d.node_mut(at) {
            *slot = m;
        }
    }
    out.extend(listed.into_iter().map(|(id, _)| id));
}

/// Can [`settle_expanded_ids`] refuse the art that object `n` of `d` expands to? It can refuse any art when
/// few ids are left, and otherwise only art with a blend that becomes a group. Such a blend is in `n`, in a
/// symbol that `n` shows as an instance or as an inline graphic of type, or in a placed document, which
/// counts as holding one. Opacity masks and the symbols that a symbol shows are looked through as well.
fn can_be_refused(d: &Document, n: &Node) -> bool {
    /// More ids than the objects of one expansion can take.
    const ENOUGH_IDS: u64 = 1 << 32;
    if d.ids_left() < ENOUGH_IDS {
        return true;
    }
    let mut found = false;
    let mut seen = HashSet::new();
    let mut parts = vec![n];
    while let Some(part) = parts.pop() {
        let mut names: Vec<&str> = vec![];
        vectorcraft_doc::swatches::walk_with_masks(part, &mut |n| match &n.kind {
            NodeKind::Blend { .. } | NodeKind::PlacedDocument(_) => found = true,
            NodeKind::SymbolInstance { symbol, .. } => names.push(symbol),
            NodeKind::Text(t) => names.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|art| art.symbol.as_str())),
            _ => {}
        });
        if found {
            return true;
        }
        for name in names {
            if seen.insert(name)
                && let Some(symbol) = d.symbol(name)
            {
                parts.push(&symbol.art);
            }
        }
    }
    false
}

/// Give the objects in `m`, art that takes the place of object `at` of `d`, ids that no other object has.
/// Art of a symbol instance has the ids of the symbol's own art, which every other instance expands with
/// too: here its objects, those in opacity masks included, get ids of their own, in `listed`, `skip` and
/// `raster` as well ([`Document::renumber_borrowed`]). `next` is the next id of `d` from before `m` was
/// made. The objects of `at` and those made since keep theirs. The connector ends whose ports the art has
/// moved are detached ([`Document::release_moved_connector_ends`]). A blend from a symbol whose keys take
/// random values becomes the group of its keys and steps ([`Node::group_random_blends`]). False when that
/// makes more objects than are left, or when too few ids are left.
fn settle_expanded_ids(
    d: &mut Document,
    m: &mut Node,
    (at, next): (NodeId, u64),
    listed: &mut [Listed],
    skip: &mut AppearanceSkip,
    raster: &mut RasterBudget,
) -> bool {
    fn ids_of(m: &Node) -> Vec<NodeId> {
        let mut ids = vec![];
        m.walk(&mut |n| ids.push(n.id));
        ids
    }
    let mut own = HashSet::from([at]);
    if let Some(n) = d.node(at) {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
            own.insert(n.id);
        });
    }
    let made = next..d.peek_next_id();
    let before = (!listed.is_empty()).then(|| ids_of(m));
    let borrowed = |id: NodeId| !made.contains(&id.0) && !own.contains(&id);
    let mut pairs = d.renumber_borrowed(m, borrowed);
    if let Some(before) = before.filter(|_| !pairs.is_empty()) {
        let after = ids_of(m);
        let mut renamed = HashMap::new();
        for &(old, new) in &pairs {
            renamed.entry(old).or_insert(new);
        }
        // Two instances in one group have the same ids until now: the place tells which object is listed.
        for (id, at) in listed.iter_mut() {
            let old = *id;
            let placed = after.get(*at).filter(|_| before.get(*at) == Some(&old));
            *id = placed.or_else(|| renamed.get(&old)).copied().unwrap_or(old);
        }
    }
    let made = next..d.peek_next_id();
    let borrowed = |id: NodeId| !made.contains(&id.0) && !own.contains(&id);
    if m.holds_random_blend(&borrowed) {
        if raster.within_object_limit(|_| m.group_random_blends(&borrowed)) != Some(true) {
            return false;
        }
        pairs.extend(d.renumber_borrowed(m, borrowed));
    }
    let made = next..d.peek_next_id();
    let mut left = false;
    vectorcraft_doc::swatches::walk_with_masks(m, &mut |n| left |= !made.contains(&n.id.0) && !own.contains(&n.id));
    if left {
        return false;
    }
    let expanded: HashSet<NodeId> = listed.iter().map(|(id, _)| *id).collect();
    for (old, new) in pairs {
        skip.copied(old, new);
        if raster.refused.contains(&old) && !expanded.contains(&new) {
            raster.refused.insert(new);
        }
    }
    d.release_moved_connector_ends(m);
    d.note_links(m);
    true
}

/// Clip group `group` of `d` with only its clipping path expanded ([`expanded_node`]): the art it
/// clips and its own fills, strokes and effects stay as they are. When the clipping path's paint
/// makes a group around the clip group, the effects go on that group, which holds all they applied
/// to, and the fills and strokes stay on the clip group, inside its region.
fn expanded_clip_alone(
    d: &mut Document,
    group: NodeId,
    brushes: &[vectorcraft_brush::Brush],
    skip: &mut AppearanceSkip,
    out: &mut Vec<Listed>,
    raster: &mut RasterBudget,
) -> Option<Node> {
    let mut g = d.node(group)?.clone();
    let appearance = std::mem::take(&mut g.appearance);
    // The clipping path as Don't Fill Open Paths draws what it paints.
    let clip_at = g.clipping_path_index()?;
    let clip = g.clipping_path()?.clone();
    let (mut form, unseen) = drawn_clip(&DrawnFills::of(d), &clip);
    let formed = form != *clip;
    if formed {
        d.name_expandable(&clip, &mut form, &unseen);
    }
    if formed && let Some(slot) = g.children_mut().and_then(|ch| ch.get_mut(clip_at)) {
        *slot = Arc::new(form.clone());
    }
    let members: HashSet<_> = g.children_over_clipping_path().skip(1).map(|c| c.id).collect();
    let painted = g.clipping_path().is_some_and(|c| effects::clip_paints_kept(c));
    let clipped: Vec<NodeId> = members.iter().copied().filter(|id| !skip.other.contains(id)).collect();
    let before = out.len();
    skip.other.extend(&clipped);
    let m = expanded_node(d, g, brushes, skip, out, raster);
    for id in &clipped {
        skip.other.remove(id);
    }
    let mut m = m?;
    if formed {
        open_fills::settle_expanded(&mut m, &clip, &form, &unseen);
    }
    m.appearance = appearance;
    if painted {
        // List the separated paint pieces, including those with basic appearances.
        let inner = if m.clips() { Some(&m) } else { m.children()?.iter().find(|c| c.clips()).map(Arc::as_ref) };
        let mut pieces = HashSet::new();
        if let Some(inner) = inner {
            pieces.extend(inner.children()?.iter().map(|c| c.id));
        }
        if !m.clips() {
            pieces.extend(m.children()?.iter().filter(|c| inner.is_none_or(|g| g.id != c.id)).map(|c| c.id));
        }
        pieces.retain(|id| !members.contains(id));
        let mut at = 0;
        m.walk(&mut |c| {
            if pieces.contains(&c.id) && !out[before..].iter().any(|(id, _)| *id == c.id) {
                out.push((c.id, at));
            }
            at += 1;
        });
    }
    if !m.clips()
        && !m.appearance.items.is_empty()
        && let Some(i) = m.children().and_then(|ch| ch.iter().position(|c| c.clips()))
    {
        let mut own = m.appearance.clone();
        own.effects.clear();
        m.appearance.items.clear();
        m.appearance.contents_index = None;
        if let Some(inner) = m.children_mut().and_then(|ch| ch.get_mut(i)) {
            Arc::make_mut(inner).appearance = own;
        }
    }
    Some(m)
}

/// Describes what happened to the object when its copies were evaluated.
enum CopiedArt {
    /// The object stays as it is.
    Unchanged,
    /// The object became its art.
    Replaced,
    /// The object needs resources from its placement.
    FromPlacement,
}

/// Replace `n`, a group, layer or live object whose Transform effect's copies each carry the raster
/// effects listed before it, or those of a group's or layer's own fills and strokes
/// ([`effects::copies_carry_raster`]), with its art ([`effects::evaluate_to_adjust`], and for a live
/// object [`effects::expand_outlined`]):
/// the copies become groups of their own with those effects, and they and what they hold get ids
/// of their own, so they expand as its members do; the raster effects after the Transform effect
/// stay on `n`. A copy that repeats an id ([`repeats_an_id`]) and holds a random Transform effect
/// ([`has_seeded`]) expands before its ids change ([`expand_in_place`]), as [`expand_pieces`] does,
/// and `members` gets what that expansion lists, by the copy's new id. `out` gets `n` unless
/// `listed` says it is there.
/// Any object with a 3D effect is replaced in the same way when each copy of its solids carries its
/// raster effects: with the group of those copies ([`effects::expand_carrying_solids`]). So is any other
/// object whose copies each cast shadows or outer glows ([`copies_cast_shadows`]), with its art as for a live
/// object, or that of a path with a random brush as the canvas draws it ([`effects::expand_outlined_on_one_path`]).
/// Those copies expand together or not at all ([`expanded_effects`]). What those solids, the art of a group or
/// layer and that of such an object use of a placed document's file joins `d` ([`join_file_resources`]).
/// If the copies of a live object need resources held only by a placed file, return `FromPlacement`.
/// The object, its copies, and their raster effects become one image when there are raster effects to draw.
/// When only what a graph or Shaper group in the copies keeps needs such resources ([`keeps_placed_looks`]),
/// the art is made again in the document that [`solids_document`] gives, and the resources join `d`.
/// Returns `Err` without changing `n` if the resources can't join, or if a copy keeps a random Transform
/// effect after partial expansion. Changing that copy's IDs would change its seed.
fn copies_carrying_raster(
    d: &mut Document,
    n: &mut Node,
    brushes: &[vectorcraft_brush::Brush],
    skip: &mut AppearanceSkip,
    members: &mut std::collections::HashMap<NodeId, Vec<Listed>>,
    (out, listed): (&mut Vec<Listed>, &mut bool),
    raster: &mut RasterBudget,
) -> std::result::Result<CopiedArt, OverBudget> {
    let copies = carries_copies(n);
    let container = is_container(n);
    let live = copies && !container;
    let casts = copies_cast_shadows(d, n);
    let mut within = if !live && !casts && holds_solids(d, n) { solids_document(d, n) } else { None };
    let joins = raster.files_joined;
    let objects = raster.room().objects;
    let art = if copies && container {
        let evaluate = |d: &Document| effects::drawing_three_d_members(false, || effects::evaluate_to_adjust(Some(d), n));
        art_with_file_resources(d, n, within.take(), raster, &evaluate)?
    } else if casts {
        let symbol = placed_symbol_art(d, n);
        // A random brush runs along the copies made before the shadows as along one path.
        let on_one_path = vectorcraft_flatten::expand::random_brushed(d, brushes, n);
        let evaluate = |d: &Document| {
            effects::drawing_three_d_members(false, || {
                if on_one_path { effects::expand_outlined_on_one_path(Some(d), n) } else { effects::expand_outlined(Some(d), n, symbol.as_ref()) }
            })
        };
        art_with_file_resources(d, n, None, raster, &evaluate)?
    } else if live {
        live_copies_art(d, n)
    } else {
        effects::drawing_three_d_members(false, || {
            let d = within.as_mut().unwrap_or(d);
            effects::expand_carrying_solids(d, n)
        })
    };
    let Some(mut m) = art else { return Ok(CopiedArt::Unchanged) };
    if live {
        if needs_placed_resources(d, &m) {
            return Ok(CopiedArt::FromPlacement);
        }
        let file = if keeps_placed_looks(d, &m) { solids_document(d, n) } else { None };
        if let Some(file) = file {
            // The art made again takes the place of the first, which takes nothing from the object limit.
            raster.set_objects_left(objects);
            let Some(art) = live_copies_art(&file, n) else { return Ok(CopiedArt::Unchanged) };
            (m, within) = (art, Some(file));
        } else if let Some(plain) = without_placed_brushes(d, &m) {
            m = plain;
        }
    }
    if let Some(within) = &mut within {
        if !join_file_resources(d, within, &mut m, raster) {
            raster.effects_left += 1;
            return Err(OverBudget);
        }
        raster.files_joined += 1;
    }
    let joined = (raster.files_joined != joins).then(|| vectorcraft_brush::library(d));
    let recolors = effects::adjusts_evaluated_art(Some(d), n);
    let mut m = recolored_art(d, n, m, raster, recolors)?;
    let brushes = joined.as_deref().unwrap_or(brushes);
    let mut seen = std::collections::HashSet::from([n.id]);
    let inside = !live && !casts && m.knocks_out(raster.knocked_out);
    for c in m.children_mut().into_iter().flatten().filter(|c| !c.is_ruler_guide()) {
        let c = Arc::make_mut(c);
        let left = raster.left_counts();
        let mut expanded =
            (has_seeded(c) && repeats_an_id(c, &seen)).then(|| raster.with_knockout(inside, |raster| expand_in_place(d, c, brushes, skip, raster)));
        if expanded.is_some() && raster.left_counts() != left && has_seeded(c) {
            return Err(OverBudget);
        }
        fresh_ids_listed(d, c, &mut seen, expanded.as_deref_mut().unwrap_or_default(), skip);
        if let Some(expanded) = expanded {
            members.insert(c.id, expanded);
        }
    }
    if !*listed {
        out.push((n.id, 0));
        *listed = true;
    }
    *n = m;
    Ok(CopiedArt::Replaced)
}

/// The copies of live object `n` made in `d`, for [`copies_carrying_raster`]. The brushed strokes of a placed
/// file name it, so that [`needs_placed_resources`] and [`join_file_resources`] find their brushes.
fn live_copies_art(d: &Document, n: &Node) -> Option<Node> {
    let _brushes = vectorcraft_doc::placed_document::BrushOwners::name();
    effects::drawing_three_d_members(false, || effects::expand_outlined(Some(d), n, None))
}

/// Does `n`, art made from a live object, use an image, material texture, symbol, pattern or brush
/// of a placed file ([`vectorcraft_doc::placed_document::RESOURCE_PREFIX`]) that `d` does not hold?
fn needs_placed_resources(d: &Document, n: &Node) -> bool {
    lacks_placed_resources(d, n, true)
}

/// [`needs_placed_resources`], with the brushes of placed files counted only with `brushes`.
fn lacks_placed_resources(d: &Document, n: &Node, brushes: bool) -> bool {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::AppearanceItem;
    use vectorcraft_doc::placed_document::RESOURCE_PREFIX;
    use vectorcraft_doc::swatches::{node_paints, override_paints, walk_with_masks};

    let missing_image = |key: &str| key.starts_with(RESOURCE_PREFIX) && !d.images.contains_key(key);
    let missing_symbol = |name: &str| name.starts_with(RESOURCE_PREFIX) && !d.symbols.iter().any(|s| s.name == name);
    // A stroke whose file is read and has no brush of that name is drawn without one. The copies of an
    // effect name the same brushes, so each brush is looked up once.
    let mut looked_up = HashMap::<(String, String), bool>::new();
    let mut missing_brush = |key: &str, name: &str| {
        *looked_up.entry((key.into(), name.into())).or_insert_with(|| {
            !d.prepared_placement(key) && (d.placed_brush_owner(key).is_none() || vectorcraft_brush::mounted_brush(d, key, name).is_some())
        })
    };
    let mut missing = false;
    walk_with_masks(n, &mut |c| {
        if missing {
            return;
        }
        let (named, type_path) = match &c.kind {
            NodeKind::Image(im) => (missing_image(&im.key), None),
            NodeKind::PlacedDocument(p) => (missing_image(&p.key), None),
            NodeKind::SymbolInstance { symbol, .. } => (missing_symbol(symbol), None),
            NodeKind::Text(t) => (t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|i| missing_symbol(&i.symbol)), t.type_path_paint.as_deref()),
            _ => (false, None),
        };
        missing = named
            || c.appearance.material_texture_keys().chain(type_path.into_iter().flat_map(|a| a.material_texture_keys())).any(missing_image)
            || node_paints(c)
                .chain(override_paints(c))
                .any(|p| matches!(p, Paint::Pattern { pattern, .. } if pattern.starts_with(RESOURCE_PREFIX) && d.pattern(pattern).is_none()))
            || c.appearance.items.iter().chain(type_path.into_iter().flat_map(|a| &a.items)).any(|item| match item {
                // A stroke at 0% opacity counts: a Rasterize effect can still clip its background to it.
                AppearanceItem::Stroke(s) if brushes && effects::paints(item) => {
                    s.brush.as_deref().zip(s.brush_placement.as_deref()).is_some_and(|(name, key)| missing_brush(key, name))
                }
                _ => false,
            });
    });
    missing
}

/// Does a Shaper group in `n` keep an appearance whose stroke has a brush for its faces or edges?
fn keeps_brushed_looks(n: &Node) -> bool {
    let mut keeps = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
        let mut looks = c.extras().shaper.iter().flat_map(|spec| spec.looks()).flat_map(|look| &look.items);
        keeps = keeps || looks.any(|item| matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some()));
    });
    keeps
}

/// Do the paints that a graph in `n` keeps, or the appearances that a Shaper group in it keeps, use a
/// pattern or material texture of a placed file that `d` does not hold, or a brush, which can be of one?
/// The graph or group takes them when it is drawn again.
fn keeps_placed_looks(d: &Document, n: &Node) -> bool {
    use vectorcraft_doc::placed_document::RESOURCE_PREFIX;

    let missing_pattern =
        |p: &Paint| matches!(p, Paint::Pattern { pattern, .. } if pattern.starts_with(RESOURCE_PREFIX) && d.pattern(pattern).is_none());
    let missing_image = |key: &str| key.starts_with(RESOURCE_PREFIX) && !d.images.contains_key(key);
    let mut missing = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
        let mut looks = c.extras().shaper.iter().flat_map(|spec| spec.looks());
        missing = missing
            || vectorcraft_doc::swatches::graph_paints(c).any(missing_pattern)
            || looks.any(|look| look.items.iter().any(|item| missing_pattern(item.paint())) || look.material_texture_keys().any(missing_image));
    });
    missing || keeps_brushed_looks(n)
}

/// `n` with the strokes in it and in its opacity masks that name a brush of a placed file made plain,
/// where `d` is not prepared with that file. [`needs_placed_resources`] found none that paints with such a brush.
/// The name alone, which a save keeps, would give the stroke the brush of that name in `d`. `None`
/// when no stroke names one; art without such a stroke stays shared with the other copies.
fn without_placed_brushes(d: &Document, n: &Node) -> Option<Node> {
    use vectorcraft_doc::{Appearance, AppearanceItem};

    let cleared = |look: &Appearance| {
        let mut out: Option<Appearance> = None;
        for (i, item) in look.items.iter().enumerate() {
            if matches!(item, AppearanceItem::Stroke(s) if s.brush_placement.as_deref().is_some_and(|key| !d.prepared_placement(key)))
                && let AppearanceItem::Stroke(s) = &mut out.get_or_insert_with(|| look.clone()).items[i]
            {
                (s.brush, s.brush_placement, s.brush_space) = (None, None, None);
            }
        }
        out
    };
    let mut out: Option<Node> = None;
    if let Some(look) = cleared(&n.appearance) {
        *out.get_or_insert_with(|| n.clone()).appearance = look;
    }
    if let NodeKind::Text(t) = &n.kind
        && let Some(look) = t.type_path_paint.as_deref().and_then(cleared)
        && let NodeKind::Text(t) = &mut out.get_or_insert_with(|| n.clone()).kind
    {
        t.type_path_paint = Some(Box::new(look));
    }
    if n.extras().shaper.iter().flat_map(|spec| spec.looks()).any(|look| cleared(look).is_some())
        && let Some(spec) = &mut out.get_or_insert_with(|| n.clone()).extras_mut().shaper
    {
        for look in spec.looks_mut() {
            if let Some(plain) = cleared(look) {
                *look = plain;
            }
        }
    }
    if let Some(art) = n.extras().mask.as_ref().and_then(|m| without_placed_brushes(d, &m.art))
        && let Some(mask) = &mut out.get_or_insert_with(|| n.clone()).extras_mut().mask
    {
        mask.art = Arc::new(art);
    }
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        if let Some(c) = without_placed_brushes(d, c)
            && let Some(children) = out.get_or_insert_with(|| n.clone()).children_mut()
        {
            children[i] = Arc::new(c);
        }
    }
    out
}

/// Is `n` a group, layer or live object whose Transform effect's copies each carry the raster effects
/// listed before it, or those of a group's or layer's own fills and strokes
/// ([`copies_carrying_raster`])?
fn carries_copies(n: &Node) -> bool {
    (is_container(n) || vectorcraft_doc::live::is_live(n)) && effects::copies_carry_raster(n)
}

/// Do the copies that a Transform effect makes of `n`, a path, compound path, type, image or symbol
/// instance, each carry shadows or outer glows of `n` ([`copies_carrying_raster`])? Those of one copy fall on
/// the copies under it, which one image of them all below the copies cannot show. Copies that share that one
/// image on a white background ([`rasterfx::copies_share_image`]) do not count, nor do copies of the solids of a
/// 3D effect ([`effects::solids_may_carry_raster`]).
fn copies_cast_shadows(d: &Document, n: &Node) -> bool {
    !is_container(n)
        && !vectorcraft_doc::live::is_live(n)
        && !effects::solids_may_carry_raster(n)
        && !effects::raster_effects(&n.appearance.effects).is_empty()
        && effects::copies_carry_raster(n)
        && rasterfx::raster_fx(n).iter().all(effects::RasterFx::is_below)
        && !rasterfx::copies_share_image(d, n)
}

/// The place of the lowest fill or stroke of `n` whose shadows and outer glows become images with the object
/// that it becomes ([`rasterfx::split_at`]). It is 0 for a path or compound path whose copies each carry those
/// of its fills and strokes ([`effects::has_copied_row_raster`]), as they fall on the copies under them as well,
/// unless the copies share one image ([`rasterfx::copies_share_image`]).
fn image_row(d: &Document, n: &Node) -> usize {
    let carried = effects::has_copied_row_raster(n)
        && !effects::has_solid(n)
        && !effects::has_revolve(n)
        && rasterfx::raster_fx(n).iter().all(effects::RasterFx::is_below)
        && !rasterfx::copies_share_image(d, n);
    if carried { 0 } else { rasterfx::split_at(d, n) }
}

/// The art that symbol instance `n` places ([`vectorcraft_render::instance_art`]). `None` for any other object,
/// and for an instance whose symbol `d` does not have.
fn placed_symbol_art(d: &Document, n: &Node) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    d.symbols.iter().find(|s| s.name == *symbol).map(|s| vectorcraft_render::instance_art(&s.art, n))
}

/// Is the art of path or compound path `n`, whose shadows and outer glows are in one image below its copies
/// ([`rasterfx::copies_share_image`]), made with those effects, which then come off it ([`copied_path_art`])?
/// `v` is `n` without them. Each copy that carries them is an object of its own on the canvas, and most other
/// copies are contours of one path. Later effects that take the copies together reshape them by that, and so a
/// random brush, for which `brushed` is set, takes its values along them. Any other `n` looks the same made from `v`,
/// and so does one with a 3D effect, whose solids are copied.
fn needs_carried_copies(d: &Document, n: &Node, v: &Node, brushed: bool) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && !effects::has_solid(n)
        && !effects::has_revolve(n)
        && rasterfx::copies_share_image(d, n)
        && (brushed || !effects::expands_to_copies(v))
}

/// The art of `n`, a path or compound path that its Transform effects copy or change
/// ([`effects::expand_outlined`]), without its raster effects when `strips` is set. With `brushed`, for a stroke
/// whose brush varies at random, copies that the canvas draws as contours of one path stay on one path: the
/// brush takes its random values for them in turn, and would take others along each copy alone.
fn copied_path_art(d: &Document, n: &Node, brushed: bool, strips: bool) -> Option<Node> {
    let art = if brushed { effects::expand_outlined_on_one_path(Some(d), n) } else { effects::expand_outlined(Some(d), n, None) };
    let mut art = art?;
    if strips {
        rasterfx::strip_raster(&mut art, true);
    }
    Some(art)
}

/// Does `n`, something in it, or the art of the symbol it places when a color adjustment makes it
/// that art, hold a random Transform effect ([`has_seeded`])? The raster budget can then leave `n`
/// as it is after part of it expanded ([`expand_pieces`], Crop Marks).
fn holds_seeded(d: &Document, n: &Node) -> bool {
    has_seeded(n)
        || match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } if effects::has_adjustment(n) => {
                d.symbols.iter().find(|s| s.name == *symbol).is_some_and(|s| has_seeded(&s.art))
            }
            _ => false,
        }
}

/// [`expand_node`] of `n`, which need not be in `d`: `n` with its appearance expanded, `None` when
/// there is nothing to expand or the object is left as it is because of a raster limit, a
/// stroke outline failure or an incomplete geometry effect. `raster` counts objects left for each of those reasons. `out` gets the
/// objects whose appearance expands, by places in the walk of the expanded `n`, `n`'s first when
/// its own does. The objects `skip` lists are not expanded. The art keeps `n`'s text wrap options
/// ([`take_joinable_wrap`]), or `raster` records that the outline limit drops them or that its pieces are too
/// many to join for a negative offset or an inverted wrap.
fn expanded_node(
    d: &mut Document,
    n: Node,
    brushes: &[vectorcraft_brush::Brush],
    skip: &mut AppearanceSkip,
    out: &mut Vec<Listed>,
    raster: &mut RasterBudget,
) -> Option<Node> {
    let wrapped = n.extras().wrap.is_some().then(|| n.clone());
    let before = raster.wrap_dropped;
    let parts_knock_out = parts_can_knock_out(&n);
    let Some(mut m) = expanded_parts(d, n, brushes, skip, out, raster) else {
        raster.wrap_dropped = before;
        return None;
    };
    keep_one_element(&mut m, parts_knock_out, raster.knocked_out);
    if let Some(from) = wrapped {
        let dropped = take_joinable_wrap(&mut m, &from);
        // The parts of a group keep options of their own. Those of any other object hold copies of
        // its options, which go in either case.
        let of_parts = is_container(&from) && raster.wrap_dropped;
        raster.wrap_dropped = before || of_parts || dropped;
    }
    Some(m)
}

/// Whether `art` lacks `from`'s text wrap options and exceeds the outline limit for transferring them.
fn wrap_lost_to_outline_limit(from: &Node, art: &Node) -> bool {
    use vectorcraft_doc::text::{MAX_TAKEN_WRAP, wrap_outline_units};

    if from.extras().wrap.is_none() || art.extras().wrap.is_some() {
        return false;
    }
    let size = wrap_outline_units(art);
    size > MAX_TAKEN_WRAP && size > wrap_outline_units(from)
}

/// Whether the outline limit drops wrap options from a clipping region or any of its members.
/// `region_id` gives the region's ID before expansion when it can be reassigned.
fn clip_lost_wrap<'a>(source: &Node, regions: impl IntoIterator<Item = &'a Node>, region_id: Option<NodeId>) -> bool {
    let mut wrapped = HashMap::new();
    source.walk(&mut |c| {
        if c.extras().wrap.is_some() {
            wrapped.insert(c.id, (c, false, false));
        }
    });
    if wrapped.is_empty() {
        return false;
    }
    for region in regions {
        region.walk(&mut |c| {
            let id = if std::ptr::eq(c, region) { region_id.unwrap_or(c.id) } else { c.id };
            if let Some((from, dropped, kept)) = wrapped.get_mut(&id) {
                *dropped |= wrap_lost_to_outline_limit(from, c);
                *kept |= c.extras().wrap.is_some();
            }
        });
    }
    wrapped.values().any(|(_, dropped, kept)| *dropped && !*kept)
}

/// The source clipping path and its separated region when the source or a member has text wrap options.
/// The region clips `group` itself or an inner group beside the clipping path's paint.
fn separated_wrapped_clip<'a, 'b>(source: &'a Node, group: &'b Node) -> Option<(&'a Node, &'b Node)> {
    let clip: &Node = source.clipping_path()?;
    let mut wrapped = false;
    clip.walk(&mut |c| wrapped |= c.extras().wrap.is_some());
    if !wrapped {
        return None;
    }
    let owner: &Node = if group.clips() { group } else { group.children()?.iter().find(|c| c.id == source.id && c.clips())? };
    let region = owner.clipping_path()?.as_ref();
    Some((clip, region))
}

/// Check for wrap loss at separation or expansion when a tracked region survives as a clipping member.
/// A separated path carries the clipping mark. Brush clips have IDs of their own.
fn expanded_clip_lost_wrap(source: &Node, separated: &Node, group: &Node, ids: &HashSet<NodeId>, lost_at_separation: bool) -> bool {
    let marked = separated.is_clipping_path();
    let mut regions = vec![];
    group.walk(&mut |n| {
        if let Some(region) = n.clipping_path() {
            let is_region = match region.kind {
                NodeKind::Path { clipping, .. } => clipping || !marked,
                NodeKind::Image(_) => false,
                _ => true,
            };
            if ids.contains(&region.id) && is_region {
                regions.push(region.as_ref());
            }
        }
    });
    !regions.is_empty() && (lost_at_separation || clip_lost_wrap(source, regions, Some(separated.id)))
}

/// List the clipping path with the art made of what it paints, which has its ID so far: the frame
/// behind the clip, or else the region, which is on top of the clipped fills.
fn list_clipping_path(group: &Node, clip: NodeId, out: &mut Vec<Listed>, before: usize) {
    let (mut at, mut found, mut in_clip) = (0, None, false);
    group.walk(&mut |c| {
        in_clip |= c.clipping_path().is_some_and(|path| path.id == clip);
        if found.is_none() && c.id == clip && (!in_clip || c.is_clipping_path()) {
            found = Some(at);
        }
        at += 1;
    });
    if let Some(at) = found
        && !out[before..].iter().any(|(_, listed)| *listed == at)
    {
        out.push((clip, at));
    }
}

/// [`expanded_node`], whose art need not have `n`'s text wrap options.
fn expanded_parts(
    d: &mut Document,
    n: Node,
    brushes: &[vectorcraft_brush::Brush],
    skip: &mut AppearanceSkip,
    out: &mut Vec<Listed>,
    raster: &mut RasterBudget,
) -> Option<Node> {
    let id = n.id;
    if let Some(room) = skip.clip_reservations.remove(&id) {
        let reserved = room.min(raster.room());
        raster.set_room(raster.room().past(reserved));
        let result = expanded_node(d, n, brushes, skip, out, raster);
        raster.set_room(raster.room().plus(reserved));
        skip.clip_reservations.insert(id, room);
        return result;
    }
    if skip.keeps(&n) && skip.clip_trial {
        skip.clip_trial_remaining.insert(id, raster.room());
    }
    if skip.keeps(&n) || !expandable(&n) {
        return None;
    }
    let refusals = raster.refusals;
    let Some(parts) = raster.try_complete(|_| separate_expandable_parts(d, &n, skip)) else {
        let clip = n.clipping_path().map(|c| c.id);
        raster.note_refused(clip.unwrap_or(id), refusals);
        let clip = clip?;
        // Without its clipping path too, an expansion inside one that is past the object limit fails.
        if !skip.other.insert(clip) {
            return None;
        }
        let result = expanded_node(d, n, brushes, skip, out, raster);
        skip.other.remove(&clip);
        return result;
    };
    if let Some((mut group, clip)) = parts {
        // Type and its frame are one element, and a clip group and its clipping path's stroke are one too.
        effects::keep_knockout_element(&n, raster.knocked_out, &mut group);
        keep_one_element(&mut group, parts_can_knock_out(&n), raster.knocked_out);
        let before = out.len();
        let painted = clip.is_some() && n.clipping_path().is_some_and(|c| effects::clip_paints_kept(c));
        let discards = painted || has_seeded_frame(&group);
        let unexpanded = Unexpanded::of(d, discards && effects::shows_placed_document(&d.symbol_boxes(), &n), discards, raster);
        let (left, wrap_dropped) = (raster.left_counts(), raster.wrap_dropped);
        let restore = |d: &mut Document, out: &mut Vec<Listed>, raster: &mut RasterBudget| {
            out.truncate(before);
            unexpanded.restore(d, raster);
            raster.wrap_dropped = wrap_dropped;
        };
        let mut reserved = vec![];
        if let Some(clip) = clip
            && painted
            && !skip.clip_trial
        {
            // Check clipping paint before expanding any of the clipped members.
            let saved = skip.clone();
            skip.clip_trial = true;
            skip.other.extend(n.children_over_clipping_path().skip(1).map(|c| c.id));
            let start = raster.room();
            let mut trial = group.clone();
            trial.appearance = Default::default();
            if !trial.clips()
                && let Some(inner) = trial.children_mut().into_iter().flatten().find(|c| c.id == id && c.clips())
            {
                Arc::make_mut(inner).appearance = Default::default();
            }
            let _ = expanded_node(d, trial, brushes, skip, out, raster);
            let remaining = raster.room();
            let trial_remaining = std::mem::take(&mut skip.clip_trial_remaining);
            restore(d, out, raster);
            *skip = saved;
            if raster.left_counts() != left {
                raster.leave_parent(left);
                raster.note_refused(clip, refusals);
                skip.other.insert(clip);
                let result = expanded_node(d, n, brushes, skip, out, raster);
                skip.other.remove(&clip);
                return result;
            }
            // The paint is made again below, in place of what the check made.
            raster.set_objects_left(start.objects);
            // Frame and fill paint precede these members; reserve the remaining paint.
            for c in n.children_over_clipping_path().skip(1) {
                let used = trial_remaining.get(&c.id).copied().unwrap_or(start).past(remaining);
                let previous = skip.clip_reservations.insert(c.id, used);
                reserved.push((c.id, previous));
            }
        }
        let tracked_clip = clip.and_then(|_| separated_wrapped_clip(&n, &group)).map(|(source, region)| {
            skip.clip_regions.push(HashSet::from([region.id]));
            (source, region, clip_lost_wrap(source, [region], None))
        });
        let expanded = expanded_node(d, group.clone(), brushes, skip, out, raster);
        let clip_dropped_wrap = tracked_clip.is_some_and(|(source, region, lost_at_separation)| {
            skip.clip_regions
                .pop()
                .is_some_and(|ids| expanded_clip_lost_wrap(source, region, expanded.as_ref().unwrap_or(&group), &ids, lost_at_separation))
        });
        for (id, previous) in reserved {
            skip.clip_reservations.remove(&id);
            if let Some(previous) = previous {
                skip.clip_reservations.insert(id, previous);
            }
        }
        let mut group = match expanded {
            Some(group) => group,
            // Keep the baked clipping region even when only the clipped art failed.
            None if clip.is_some() && (raster.left_counts() == left || n.appearance.items.is_empty() && n.appearance.effects.is_empty()) => group,
            None => return None,
        };
        raster.wrap_dropped |= clip_dropped_wrap;
        if let Some(clip) = clip {
            list_clipping_path(&group, clip, out, before);
        }
        // A partially expanded frame cannot take a new id while it keeps an id-seeded effect.
        if raster.left_counts() != left && has_seeded_frame(&group) {
            restore(d, out, raster);
            raster.leave_parent(left);
            raster.note_refused(id, refusals);
            return None;
        }
        // Export preparation shares the source id between the group, frame and text. Editable
        // art needs distinct ids, after evaluation so random effects keep their original seeds.
        fresh_ids_listed(d, &mut group, &mut HashSet::new(), &mut out[before..], skip);
        return Some(group);
    }
    expanded_art(d, n, brushes, skip, out, raster)
}

/// [`has_seeded`], with the effects of the frames and paths of type, which the id of the type seeds.
pub(crate) fn has_seeded_frame(n: &Node) -> bool {
    let mut frame = false;
    n.walk(&mut |n| {
        frame |= n.type_path_shape().is_some_and(|shape| has_seeded(&shape)) || n.extras().mask.as_ref().is_some_and(|m| has_seeded_frame(&m.art));
    });
    has_seeded(n) || frame
}

/// `n` with an object in it that expands differently from the rest made into parts that expand as
/// ordinary artwork do: type whose frame expands becomes a group of the frame and the characters,
/// unless a 3D effect draws it as one object ([`effects::separate_type_path`]), one image takes the raster
/// effects of the characters with the frame ([`rasterfx::expands_with_frame`]), or the frame draws nothing and
/// Transform effects place the image of the characters. The clipping path of a clip group
/// becomes its region and the art of what it paints ([`expanded_clipping`]), with the id of that
/// clipping path.
fn separate_expandable_parts(d: &Document, n: &Node, skip: &AppearanceSkip) -> Option<(Node, Option<NodeId>)> {
    let places_image = || effects::rasterize_stage(n).is_some() || effects::placed_image_group(n).is_some();
    let apart = |frame: Node| expandable(&frame) && (effects::type_path_draws(&frame) || !places_image());
    if n.type_path_shape().is_some_and(apart) && !rasterfx::expands_with_frame(d, n) {
        return Some((effects::separate_type_path(d, n)?, None));
    }
    let clip = n.clipping_path()?.id;
    Some((expanded_clipping(n, skip)?, Some(clip)))
}

/// Clip group or clipping layer `n` with its clipping path expanded ([`effects::expand_clipping`]):
/// the art of what that path paints then expands as ordinary art does. `None` when nothing in the
/// clipping path expands ([`clip_expandable`]). The region goes on top of the art it clips.
fn expanded_clipping(n: &Node, skip: &AppearanceSkip) -> Option<Node> {
    if !clip_expandable(n.clipping_path()?, &|id| skip.contains(id)) {
        return None;
    }
    let mut m = effects::expand_clipping(n)?;
    m.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    Some(m)
}

/// Expand the object inside its Crop Marks group before assigning new ids to it and the marks.
/// Leave the group uncommitted if a stroke could not be outlined, a pattern or a geometry effect
/// was incomplete, or a partial expansion would change the seed of a remaining random Transform effect.
fn expand_crop_marks(
    d: &mut Document,
    mut group: Node,
    brushes: &[vectorcraft_brush::Brush],
    skip: &mut AppearanceSkip,
    out: &mut Vec<Listed>,
    listed: bool,
    raster: &mut RasterBudget,
) -> std::result::Result<Node, OverBudget> {
    let id = group.id;
    let mut seen = std::collections::HashSet::from([id]);
    let inside = group.knocks_out(raster.knocked_out);
    let mut expanded = vec![];
    for (i, c) in group.children_mut().into_iter().flatten().enumerate() {
        let c = Arc::make_mut(c);
        if i == 0 {
            let (left, strokes, patterns, geometry) = raster.left_counts();
            expanded = raster.with_knockout(inside, |raster| expand_in_place(d, c, brushes, skip, raster));
            let partial = raster.strokes_left > strokes || raster.patterns_left > patterns || raster.effects_left > geometry;
            if partial || (raster.left > left && has_seeded(c)) {
                return Err(OverBudget);
            }
            fresh_ids_listed(d, c, &mut seen, &mut expanded, skip);
        } else {
            effects::fresh_ids(d, c, &mut seen);
        }
    }
    // The group stands for the object, so it has the text wrap options and the object in it does not.
    if let Some(object) = group.children_mut().and_then(|c| c.first_mut())
        && object.extras().wrap.is_some()
    {
        let wrap = Arc::make_mut(object).extras_mut().wrap.take();
        group.extras_mut().wrap = wrap;
    }
    if !listed {
        out.push((id, 0));
    }
    out.extend(expanded.into_iter().map(|(id, at)| (id, at + 1)));
    Ok(group)
}

/// Does the canvas draw solids for `n`, from the 3D effects it has? The shaded faces are tried first,
/// since the image that Render Settings › Rendered draws in their place takes longer to make.
pub(super) fn draws_solids(d: &Document, n: &Node) -> bool {
    (effects::has_revolve(n) && (effects::revolve_art_in(Some(d), n).is_some() || effects::revolve_art_drawn_in(Some(d), n).is_some()))
        || (effects::has_solid(n) && (effects::solid_art_in(Some(d), n).is_some() || effects::solid_art_drawn_in(Some(d), n).is_some()))
}

/// Does `n`, or an object in it, in their opacity masks or in the art of the symbols they show, have a
/// 3D effect? The geometry effects of a group or layer reshape the 3D art of its members
/// ([`effects::drawing_three_d_members`]).
fn holds_solids(d: &Document, n: &Node) -> bool {
    let mut holds = false;
    let mut seen = HashSet::new();
    let mut left = vec![n];
    while let Some(n) = left.pop() {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
            holds |= effects::has_solid(c) || effects::has_revolve(c);
            if let NodeKind::SymbolInstance { symbol, .. } = &c.kind
                && seen.insert(symbol)
                && let Some(s) = d.symbols.iter().find(|s| s.name == *symbol)
            {
                left.push(&s.art);
            }
        });
        if holds {
            return true;
        }
    }
    false
}

/// The copy of `d` that the solids of `n`, and art that uses the resources of placed files
/// ([`art_with_file_resources`]), are made in when `n` shows a placed document: it has the
/// resources of the placed files ([`effects::three_d_document`]). `None` when `d` itself serves.
fn solids_document(d: &Document, n: &Node) -> Option<Document> {
    match effects::three_d_document(d, [n]) {
        Cow::Owned(within) => Some(within),
        Cow::Borrowed(_) => None,
    }
}

/// What `evaluate` makes of `n` in `d`, or in `within`, the copy of `d` that [`solids_document`] gives.
/// Art made in `d` that uses images, material textures, patterns or symbols which only a placed file
/// has ([`lacks_placed_resources`]), also in what a graph or Shaper group in it keeps
/// ([`keeps_placed_looks`]), is made again in such a copy. The resources that the art made in a
/// copy uses join `d` ([`join_file_resources`]), which [`RasterBudget::files_joined`] counts. `Ok(None)`
/// when `evaluate` makes nothing. An error, with `d` as it was and the object counted in
/// [`RasterBudget::effects_left`], when the resources can't join.
fn art_with_file_resources(
    d: &mut Document,
    n: &Node,
    within: Option<Document>,
    raster: &mut RasterBudget,
    evaluate: &dyn Fn(&Document) -> Option<Node>,
) -> std::result::Result<Option<Node>, OverBudget> {
    let room = raster.room();
    let mut within = match within {
        Some(within) => within,
        None => {
            let Some(art) = evaluate(d) else { return Ok(None) };
            if !lacks_placed_resources(d, &art, false) && !keeps_placed_looks(d, &art) {
                return Ok(Some(art));
            }
            let Some(within) = solids_document(d, n) else { return Ok(Some(art)) };
            // The art made again takes the place of the first, which takes nothing from the object limit.
            raster.set_objects_left(room.objects);
            within
        }
    };
    let Some(mut art) = evaluate(&within) else { return Ok(None) };
    if keeps_brushed_looks(&art) {
        // Made once more with strokes that name the file of their brush, which the file's brushes join by.
        raster.set_objects_left(room.objects);
        let _brushes = vectorcraft_doc::placed_document::BrushOwners::name();
        let Some(named) = evaluate(&within) else { return Ok(None) };
        art = named;
    }
    let before = d.clone();
    if join_file_resources(d, &mut within, &mut art, raster) {
        raster.files_joined += 1;
        return Ok(Some(art));
    }
    restore_document(d, before);
    raster.effects_left += 1;
    Err(OverBudget)
}

/// Make `d` the document it was at `before`. The ids given out since stay used.
fn restore_document(d: &mut Document, before: Document) {
    let next = d.peek_next_id();
    *d = before;
    d.raise_next_id(next);
}

/// What an expansion that can be discarded adds to and takes from, as it was before.
struct Unexpanded {
    /// Kept when resources of placed files can join the document.
    document: Option<Document>,
    /// The keys of the document's images, without a document.
    images: Option<HashSet<String>>,
    /// The images and pixels that the raster budget had left, and whether a blend mode was lost.
    budget: (u32, u64, bool),
    random_blend_refused: bool,
    names_in_art: super::place::adopt::NamesInArt,
}

impl Unexpanded {
    /// `joins`: whether resources of placed files can join `d`. `images`: whether to discard the images
    /// that the expansion makes.
    fn of(d: &Document, joins: bool, images: bool, raster: &RasterBudget) -> Self {
        Self {
            document: joins.then(|| d.clone()),
            images: (images && !joins).then(|| d.images.keys().cloned().collect()),
            budget: (raster.images, raster.pixels, raster.blends_lost),
            random_blend_refused: raster.random_blend_refused,
            names_in_art: raster.names_in_art.clone(),
        }
    }

    /// Discard what the expansion made. [`RasterBudget::random_blend_refused`] and
    /// [`RasterBudget::names_in_art`] go back only with the document: resources that stay in it keep their
    /// warning and their names. The ids given out since stay used, since an
    /// [`AppearanceSkip`] can list them.
    fn restore(&self, d: &mut Document, raster: &mut RasterBudget) {
        if let Some(before) = &self.document {
            restore_document(d, before.clone());
            raster.random_blend_refused = self.random_blend_refused;
            raster.names_in_art = self.names_in_art.clone();
        } else if let Some(keys) = &self.images {
            d.images.retain(|key, _| keys.contains(key));
        }
        (raster.images, raster.pixels, raster.blends_lost) = self.budget;
    }
}

/// Bring the images, patterns, symbols, brushes and swatches that the members of `art`, a group or layer
/// made in `within` ([`solids_document`]), use into `d`, or those that `art` itself uses when it is another
/// object. The objects of `d` among them stay on their perspective planes. Sets
/// [`RasterBudget::random_blend_refused`] when a blend in the resources that joined stays live. `false` when
/// the resources can't join; `d` may have some of them then.
fn join_file_resources(d: &mut Document, within: &mut Document, art: &mut Node, raster: &mut RasterBudget) -> bool {
    d.raise_next_id(within.peek_next_id());
    let whole = !is_container(art);
    let mut nodes: Vec<Node> = if whole {
        let empty = Node::group(art.id, vec![]);
        vec![std::mem::replace(art, empty)]
    } else {
        art.children_mut().map(std::mem::take).unwrap_or_default().into_iter().map(Arc::unwrap_or_clone).collect()
    };
    let mut planes = HashMap::new();
    for n in &nodes {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
            let plane = &n.extras().perspective;
            if plane.is_some() && d.node(n.id).is_some_and(|own| own.extras().perspective == *plane) {
                planes.insert(n.id, plane.clone());
            }
        });
    }
    super::place::adopt::take_file_names(d, within, &mut nodes);
    let joined = super::place::adopt::adopt_among(d, within, &mut nodes, &mut raster.names_in_art, "Expand Appearance");
    if let Ok((_, refused)) = &joined {
        raster.random_blend_refused |= *refused;
    }
    if !planes.is_empty() {
        for n in &mut nodes {
            super::place::adopt::each_mut(n, &mut |n| {
                if let Some(plane) = planes.get(&n.id) {
                    n.extras_mut().perspective.clone_from(plane);
                }
            });
        }
    }
    if whole {
        nodes.into_iter().for_each(|one| *art = one);
    } else if let Some(members) = art.children_mut() {
        members.extend(nodes.into_iter().map(Arc::new));
    }
    joined.is_ok()
}

/// Can expanding `n` bring resources of a placed file into the document: does it show a placed document,
/// and does its art come from its 3D effect, its Crop Marks, the effects, fills and strokes of a group or
/// layer, or the outlines of an object that is no path?
fn joins_resources(d: &Document, n: &Node) -> bool {
    let evaluated = match n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => false,
        NodeKind::Group { .. } | NodeKind::Layer { .. } => !n.appearance.effects.is_empty() || !n.appearance.items.is_empty(),
        _ => true,
    };
    let own = evaluated || effects::has_crop_marks(n) || effects::has_solid(n) || effects::has_revolve(n);
    own && effects::shows_placed_document(&d.symbol_boxes(), n)
}

/// The art of symbol instance `n` when it has a color adjustment: the instance's fill tints its art
/// before the adjustment, as the canvas draws it.
fn adjusted_symbol_art(d: &Document, n: &Node) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    if !effects::has_adjustment(n) {
        return None;
    }
    let symbol = d.symbols.iter().find(|s| s.name == *symbol)?;
    Some(vectorcraft_render::instance_art(&symbol.art, n))
}

/// `n`, an object that is no group, layer or type, without its visible Pathfinder effects, which draw
/// nothing on it: what is left when none of its other effects makes art. `None` when it has none.
fn without_idle_pathfinder(n: &Node) -> Option<Node> {
    let idle = |e: &vectorcraft_doc::Effect| e.visible && effects::is_pathfinder(&e.id);
    if is_container(n) || matches!(n.kind, NodeKind::Text(_)) || !n.appearance.effects.iter().any(idle) {
        return None;
    }
    let mut n = n.clone();
    n.appearance.effects.retain(|e| !idle(e));
    Some(n)
}

/// Give `n` the colors that its color adjustments make, without those adjustments, and list it in `out`.
/// Returns whether it changed, or `None` when the result does not fit in the budget.
fn adjust_first(d: &mut Document, n: &mut Node, out: &mut Vec<Listed>, raster: &mut RasterBudget) -> Option<bool> {
    let symbol_art = adjusted_symbol_art(d, n);
    let before = n.count_with_masks();
    let adjusted = raster
        .try_render(|| {
            vectorcraft_doc::live::charging_unreserved(
                || effects::adjust_in_document(d, n, symbol_art),
                |art| art.as_ref().map_or(0, |art| art.count_with_masks().saturating_sub(before)),
            )
        })
        .flatten()?;
    let Some(m) = adjusted else { return Some(false) };
    out.push((n.id, 0));
    *n = m;
    Some(true)
}

/// Give the shown objects in `n` the colors that their own color adjustments make ([`adjust_first`]), those
/// inside an object before its own. Symbol instances keep theirs, which their art takes when it expands.
/// `None` when the result does not fit in the budget.
fn adjust_members(d: &mut Document, n: &mut Node, raster: &mut RasterBudget) -> Option<()> {
    fn adjusts(n: &Node) -> bool {
        let own = effects::has_adjustment(n) && !matches!(n.kind, NodeKind::SymbolInstance { .. });
        n.visible && (own || n.children().into_iter().flatten().any(|c| adjusts(c)))
    }
    for member in n.children_mut().into_iter().flatten().filter(|c| adjusts(c)) {
        let member = Arc::make_mut(member);
        adjust_members(d, member, raster)?;
        if effects::has_adjustment(member) {
            adjust_first(d, member, &mut vec![], raster)?;
        }
    }
    Some(())
}

/// Apply the adjustments of `n` to `art` when `recolors` is set. Returns an error when the copies
/// of its images exceed the budget.
fn recolored_art(d: &mut Document, n: &Node, art: Node, raster: &mut RasterBudget, recolors: bool) -> std::result::Result<Node, OverBudget> {
    if !recolors {
        return Ok(art);
    }
    raster.with_render_allowance(|| effects::adjust_evaluated_art(d, n, art))
}

/// Expand an ordinary node after separating any expandable type-path appearance. The art of a symbol
/// instance with a color adjustment holds instances with that adjustment too, which expand in turn. One
/// inside the art of its own symbol, where the canvas draws nothing, stays an instance. So does one
/// [`vectorcraft_doc::depth::MAX_DEPTH`] such instances deep, which counts as an effect left.
fn expanded_art(
    d: &mut Document,
    n: Node,
    brushes: &[vectorcraft_brush::Brush],
    skip: &mut AppearanceSkip,
    out: &mut Vec<Listed>,
    raster: &mut RasterBudget,
) -> Option<Node> {
    let symbol = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } if effects::has_adjustment(&n) => symbol.clone(),
        _ => return expanded_effects(d, n, brushes, skip, out, raster),
    };
    if skip.adjusted_symbols.contains(&symbol) {
        return None;
    }
    if skip.adjusted_symbols.len() >= vectorcraft_doc::depth::MAX_DEPTH {
        raster.effects_left += 1;
        return None;
    }
    skip.adjusted_symbols.push(symbol);
    let art = expanded_effects(d, n, brushes, skip, out, raster);
    skip.adjusted_symbols.pop();
    art
}

/// [`expanded_art`] of `n` whatever symbols it is in the art of.
fn expanded_effects(
    d: &mut Document,
    mut n: Node,
    brushes: &[vectorcraft_brush::Brush],
    skip: &mut AppearanceSkip,
    out: &mut Vec<Listed>,
    raster: &mut RasterBudget,
) -> Option<Node> {
    let id = n.id;
    let parts_knock_out = parts_can_knock_out(&n);
    // What `out` held before `n`: an object left as it is lists nothing.
    let listed_before = out.len();
    // Color adjustments apply to the object or to the art its other effects make.
    let mut recolors = effects::adjusts_evaluated_art(Some(d), &n);
    let mut changed = false;
    // Is `n` in `out` yet?
    let mut listed_n = false;
    // If expansion leaves `n` as it is, discard the images made for it and its pieces.
    let makes_images = effects::has_adjustment(&n)
        || !rasterfx::raster_fx(&n).is_empty()
        || matches!(n.kind, NodeKind::SymbolInstance { .. })
        || effects::has_crop_marks(&n)
        || carries_copies(&n)
        || holds_seeded(d, &n);
    let left_before = raster.left_counts();
    let refusals = raster.refusals;
    // The document before the art of a placed document in `n` brings resources of its file in, and what
    // the raster budget had left.
    let unexpanded = Unexpanded::of(d, joins_resources(d, &n), makes_images, raster);
    // `n` stays as it is: `out` lists nothing of it, and the document and the raster budget lose
    // what expanding it added and took.
    let leave = |d: &mut Document, out: &mut Vec<Listed>, raster: &mut RasterBudget| {
        out.truncate(listed_before);
        unexpanded.restore(d, raster);
        raster.leave_parent(left_before);
        raster.note_refused(id, refusals);
    };
    if effects::has_adjustment(&n) && !recolors {
        let Some(adjusted) = adjust_first(d, &mut n, out, raster) else {
            leave(d, out, raster);
            return None;
        };
        (changed, listed_n) = (adjusted, adjusted);
        if adjusted && !expandable(&n) {
            return Some(n);
        }
    }
    // The marks and the group that holds them with the object count toward the object limit.
    let added = |art: &Option<Node>| art.as_ref().map_or(0, |art| art.count_with_masks().saturating_sub(n.count_with_masks()));
    let marks = raster.within_object_limit(|_| vectorcraft_doc::live::charging_unreserved(|| effects::crop_marks_art(Some(&*d), &n), added));
    let Some(marks) = marks.flatten() else {
        raster.effects_left += 1;
        leave(d, out, raster);
        return None;
    };
    if let Some(m) = marks {
        let Ok(m) = expand_crop_marks(d, m, brushes, skip, out, listed_n, raster) else {
            leave(d, out, raster);
            return None;
        };
        return Some(m);
    }
    // Vector Bevel: the object becomes its shaded bevel facet group with fresh ids of its own.
    // Wrapped in `try_complete` so unavailable preceding plug-in effects leave the object untouched.
    let bevel = raster.try_complete(|raster| {
        let art = counted_art(&n, || effects::vector_bevel_art(d, &n));
        // The facets of a member keep its adjustment, also when the object has none.
        art.map(|m| {
            let recolors = recolors || effects::holds_adjustment(&m);
            recolored_art(d, &n, m, raster, recolors)
        })
        .transpose()
    });
    let Some(Ok(bevel)) = bevel else {
        leave(d, out, raster);
        return None;
    };
    if let Some(mut m) = bevel {
        // The facets of a member keep its adjustments, which a group without any does not apply.
        if !recolors && adjust_members(d, &mut m, raster).is_none() {
            leave(d, out, raster);
            return None;
        }
        let mut seen = std::collections::HashSet::from([id, NodeId(0)]);
        let inside = m.knocks_out(raster.knocked_out);
        for c in m.children_mut().into_iter().flatten() {
            let c = Arc::make_mut(c);
            if has_seeded(c) && repeats_an_id(c, &seen) {
                let left = raster.left_counts();
                let _ = raster.with_knockout(inside, |raster| expand_in_place(d, c, brushes, skip, raster));
                if raster.left_counts() != left && has_seeded(c) {
                    leave(d, out, raster);
                    return None;
                }
            }
            effects::fresh_ids(d, c, &mut seen);
        }
        if !m.appearance.effects.is_empty() {
            let expanded = expanded_art(d, m, brushes, skip, out, raster);
            if expanded.is_none() {
                leave(d, out, raster);
            }
            return expanded;
        }
        if !listed_n {
            out.push((id, 0));
        }
        return Some(m);
    }
    // Without facets, the adjustments recolor the object itself.
    if effects::has_vector_bevel(&n) && recolors {
        let Some(adjusted) = adjust_first(d, &mut n, out, raster) else {
            leave(d, out, raster);
            return None;
        };
        (changed, listed_n) = (adjusted, adjusted);
        recolors = false;
        if adjusted && !expandable(&n) {
            return Some(n);
        }
    }
    // Vector Halftone: the object becomes its dots, a group (with `id`) of paths with ids of their own.
    let Some(halftone) = raster.try_render(|| counted_art(&n, || vectorcraft_render::addons::halftone::art(d, &n))) else {
        leave(d, out, raster);
        return None;
    };
    if let Some(mut m) = halftone {
        let mut seen = std::collections::HashSet::from([id]);
        for c in m.children_mut().into_iter().flatten() {
            effects::fresh_ids(d, Arc::make_mut(c), &mut seen);
        }
        if !listed_n {
            out.push((id, 0));
        }
        return Some(m);
    }
    // Members of a group or layer that `expand_pieces` or `copies_carrying_raster` expanded, by id,
    // with what their expansion lists.
    let mut members = std::collections::HashMap::new();
    // Found outside `try_complete`, so that art which draws no solids counts no failure. Copies that share one
    // image on a white background carry no raster effects of their own.
    let casts = copies_cast_shadows(d, &n);
    let _pixels = rasterfx::OnWholePixels::for_copies_of(&n);
    let copied = !rasterfx::copies_share_image(d, &n)
        && (carries_copies(&n) || casts || (effects::solids_may_carry_raster(&n) && draws_solids(solids_document(d, &n).as_ref().unwrap_or(d), &n)));
    // Raster effects whose image would go past the budget stay: so does the object, with what is
    // inside it and its color adjustments (a symbol instance stays an instance of its symbol), and
    // so does a group or layer whose copies or members keep a random Transform effect after a
    // partial expansion. Check live outlines in the raster pass as well as in the vector copies:
    // a surviving fill can produce an image even after its stroke failed.
    let image = raster.try_complete(|raster| {
        let copied_art =
            if copied { copies_carrying_raster(d, &mut n, brushes, skip, &mut members, (out, &mut listed_n), raster)? } else { CopiedArt::Unchanged };
        changed |= matches!(copied_art, CopiedArt::Replaced);
        recolors &= !matches!(copied_art, CopiedArt::Replaced);
        let row = image_row(d, &n);
        raster_image(d, &n, row, matches!(copied_art, CopiedArt::FromPlacement), raster).map(|image| (row, image))
    });
    let Some(Ok((row, image))) = image else {
        leave(d, out, raster);
        return None;
    };
    // The brushes of placed files that the solids of those copies use have joined the library.
    let copied_brushes = (copied && unexpanded.document.is_some()).then(|| vectorcraft_brush::library(d));
    let brushes = copied_brushes.as_deref().unwrap_or(brushes);
    // A symbol instance with a color adjustment has become its art, and a live object or an object
    // with solids whose copies carry its raster effects the group of those copies.
    let container = is_container(&n);
    let type_row_raster = effects::has_type_row_raster(&n);
    let mut v = n.clone();
    rasterfx::strip_raster_below(&mut v, row);
    let mut splits = row < n.appearance.items.len();
    // A brushed stroke that splits off with its shadows becomes its art once they are images.
    let mut outline_failed = false;
    // The brushes of `d` once those of placed files that the art uses have joined it.
    let joined = OnceCell::<Vec<vectorcraft_brush::Brush>>::new();
    let mut stroke_art = |d: &mut Document, path: &PathData, rule: FillRule, st: &StrokeLayer| {
        if effects::raster_effects(&st.effects).is_empty() {
            match super::pathops::outlined_stroke(d, joined.get().map_or(brushes, |b| &b[..]), path, rule, st) {
                Ok(art) => art,
                Err(_) => {
                    outline_failed = true;
                    None
                }
            }
        } else {
            Some(rasterfx::stroke_piece(d, path, rule, st))
        }
    };
    let (expanded, below) = match image {
        // Blur, feather and inner glow change the object itself, and copies that use a placed file's
        // resources are drawn whole: the object becomes the image (a layer keeps it as its only member).
        Some((image, false)) => (Some(rasterfx::replace_with_image(v, image)), None),
        image => {
            // The solids of an object that shows a placed document are built in a copy of `d` that
            // has the resources of its file, and so is the 3D art of members that the effects of a group
            // or layer reshape. Other art is made in such a copy when it uses those resources
            // ([`art_with_file_resources`]).
            let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
            let has_three_d = effects::has_solid(&v) || effects::has_revolve(&v);
            let adjusts_solids = has_three_d && recolors;
            let reshaped = container && effects::has_geometry(&v.appearance.effects) && holds_solids(d, &v);
            let mut within = if has_three_d && (!path || adjusts_solids) || reshaped { solids_document(d, &v) } else { None };
            // Objects with deferred adjustments use the result of the expansion itself.
            // So do paths that a Transform effect copies or changes: it runs on their solids, as on the canvas.
            // Copies stay on one path when later effects reshape them together or a random brush runs along them.
            let brushed = vectorcraft_flatten::expand::random_brushed(d, brushes, &n);
            let carried = needs_carried_copies(d, &n, &v, brushed);
            let copies_apart = effects::has_transform_copies(&v) && (has_three_d || effects::expands_to_copies(&v) && !brushed);
            let own_shape = path && !carried && !effects::has_transform_art(&v) && !copies_apart;
            let build_solids = adjusts_solids || has_three_d && !own_shape && draws_solids(within.as_ref().unwrap_or(d), &v);
            let mut solids = false;
            let m = raster.try_complete(|raster| {
                if build_solids {
                    let doc: &mut Document = within.as_mut().unwrap_or(d);
                    let faces = effects::expand_leaf_solids(doc, &v).ok_or(OverBudget)?;
                    if let Some(faces) = faces {
                        solids = true;
                        return recolored_art(doc, &v, faces, raster, recolors).map(Some);
                    }
                    if adjusts_solids {
                        let adjusted = adjust_first(d, &mut n, out, raster).ok_or(OverBudget)?;
                        changed |= adjusted;
                        listed_n |= adjusted;
                        recolors = false;
                        v = n.clone();
                        rasterfx::strip_raster_below(&mut v, row);
                    }
                }
                if (container || matches!(n.kind, NodeKind::Text(_))) && has_three_d {
                    // One that draws no solids leaves a group's members to expand on their own.
                    Ok(None)
                } else if container {
                    // A group's or layer's own fills and strokes become art among its members.
                    let joins = raster.files_joined;
                    let evaluate = |d: &Document| effects::drawing_three_d_members(false, || effects::evaluate_to_adjust(Some(d), &v));
                    art_with_file_resources(d, &v, within.take(), raster, &evaluate)?
                        .map(|m| {
                            if raster.files_joined != joins {
                                let _ = joined.set(vectorcraft_brush::library(d));
                            }
                            let mut m = recolored_art(d, &v, m, raster, recolors)?;
                            let brushes = joined.get().map_or(brushes, |b| &b[..]);
                            let inside = m.knocks_out(raster.knocked_out);
                            members.extend(
                                raster.with_knockout(inside, |raster| {
                                    expand_pieces(d, &mut m, (false, splits), brushes, skip, &mut stroke_art, raster)
                                })?,
                            );
                            Ok(m)
                        })
                        .transpose()
                } else if own_shape {
                    let blends = splits && !rasterfx::raster_fx(&n).iter().all(effects::RasterFx::is_below) && rasterfx::splits_for_blends(&n);
                    let split = rasterfx::expand_split_path(d, &v, &mut stroke_art, blends, adjusts_solids);
                    split.map(|m| recolored_art(d, &v, m, raster, recolors)).transpose()
                } else {
                    // Type, images, symbol instances, live objects (and paths whose Transform effect copies
                    // them, each copy an object of its own, or changes their fills and strokes): through
                    // their outlines.
                    let symbol = placed_symbol_art(d, &n);
                    // A symbol instance whose active fill or stroke has only effects that paint below it
                    // (now in the image) becomes its art as well.
                    let row_raster = image.is_some() && effects::has_instance_row_raster(&n);
                    let evaluate = |d: &Document| {
                        effects::drawing_three_d_members(false, || {
                            if path {
                                return copied_path_art(d, if carried { &n } else { &v }, brushed, carried);
                            }
                            effects::expand_outlined_with_type_row_raster(Some(d), &v, symbol.as_ref(), type_row_raster)
                                .or_else(|| if row_raster { effects::instance_as_art(Some(d), &v, symbol.as_ref()) } else { None })
                        })
                    };
                    let joins = raster.files_joined;
                    let art = art_with_file_resources(d, &v, None, raster, &evaluate)?
                        .map(|m| {
                            let mut m = recolored_art(d, &v, m, raster, recolors)?;
                            let mut budget = vectorcraft_doc::MAX_SYMBOL_NODES;
                            expand_nested_instances(d, &mut m, 1, &mut budget, &mut splits, raster);
                            if raster.files_joined != joins {
                                let _ = joined.set(vectorcraft_brush::library(d));
                            }
                            let brushes = joined.get().map_or(brushes, |b| &b[..]);
                            // The parts of one element of a knockout group never knock each other out
                            // ([`keep_one_element`]).
                            let inside = parts_knock_out && m.knocks_out(raster.knocked_out);
                            raster.with_knockout(inside, |raster| expand_pieces(d, &mut m, (true, false), brushes, skip, &mut stroke_art, raster))?;
                            Ok(m)
                        })
                        .transpose()?;
                    Ok(art.or_else(|| without_idle_pathfinder(&v)))
                }
            });
            raster.strokes_left += usize::from(outline_failed);
            let Some(mut m) = m.and_then(std::result::Result::ok).filter(|_| !outline_failed) else {
                leave(d, out, raster);
                return None;
            };
            // The images, patterns, symbols, brushes and swatches that the faces use join `d`.
            if let (true, Some(within), Some(art)) = (solids, &mut within, m.as_mut()) {
                if !join_file_resources(d, within, art, raster) {
                    raster.effects_left += 1;
                    leave(d, out, raster);
                    return None;
                }
                let _ = joined.set(vectorcraft_brush::library(d));
            }
            let brushes = joined.get().map_or(brushes, |b| &b[..]);
            // A 3D effect's shadow blurred by the light's Softness keeps its blur in the art: it
            // expands in turn, to an image.
            let m = if effects::has_solid(&v) || effects::has_revolve(&v) { m.map(|m| expand_raster_pieces(d, m, brushes, skip, raster)) } else { m };
            // So do the fills and strokes whose shadows fall on the art under them, and those that
            // blend with the art behind the object (a group's or layer's did in `expand_pieces`). A
            // path with one of them is that piece itself.
            let left = raster.left_counts();
            let m = match m {
                Some(m) if splits && !container && matches!(m.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) => {
                    let mut piece = Arc::new(m);
                    expand_raster_piece(d, &mut piece, brushes, skip, raster);
                    Some(Arc::unwrap_or_clone(piece))
                }
                Some(m) if splits && !container => Some(expand_raster_pieces(d, m, brushes, skip, raster)),
                m => m,
            };
            if raster.left_counts() != left {
                leave(d, out, raster);
                return None;
            }
            // An image below goes in once the members have expanded ([`lay_image_below`]).
            match image {
                Some((image, _)) => (Some(m.unwrap_or(v)), Some(image)),
                None => (m, None),
            }
        }
    };
    let brushes = joined.get().map_or(brushes, |b| &b[..]);
    if let Some(m) = expanded {
        n = m;
        changed = true;
        if !listed_n {
            out.push((id, 0));
        }
    }
    keep_one_element(&mut n, parts_knock_out, raster.knocked_out);
    if container {
        let left = raster.left_counts();
        changed |= expand_members(d, &mut n, members, (brushes, skip), out, raster);
        // The object stays as it is when one of its copies does.
        if casts && raster.left_counts() != left {
            leave(d, out, raster);
            return None;
        }
    }
    if let Some(image) = below {
        lay_image_below(d, &mut n, image, &mut out[listed_before..], raster.knocked_out);
    }
    changed.then_some(n)
}

/// Can the parts of `n` knock each other out: is it a group, a layer or a blend? The canvas draws any
/// other object as one element, whatever its Knockout Group.
fn parts_can_knock_out(n: &Node) -> bool {
    is_container(n) || matches!(n.kind, NodeKind::Blend { .. })
}

/// Turn Knockout Group off on `art`, the group that an object became, when its pieces would knock each
/// other out there and the object's own parts can't ([`parts_can_knock_out`]). `enclosing` is whether the
/// objects around it do.
fn keep_one_element(art: &mut Node, parts_can: bool, enclosing: bool) {
    if !parts_can && art.knocks_out(enclosing) {
        art.knockout = vectorcraft_doc::Knockout::Off;
    }
}

/// Expand the members of group or layer `n`, and list what expands in them in `out`. `members` has what
/// the ones that are already expanded list. Returns whether a member changed.
fn expand_members(
    d: &mut Document,
    n: &mut Node,
    mut members: HashMap<NodeId, Vec<Listed>>,
    (brushes, skip): (&[vectorcraft_brush::Brush], &mut AppearanceSkip),
    out: &mut Vec<Listed>,
    raster: &mut RasterBudget,
) -> bool {
    let mut changed = false;
    let enclosing = raster.knocked_out;
    raster.knocked_out = n.knocks_out(enclosing);
    // The place of each member in the walk of `n`: after `n` and the members before it.
    let mut at = 1;
    let clip = n.clipping_path_index();
    let _shapes = effects::TypeOnOnePath::in_members_of(n);
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        // A layer's ruler guide expands to nothing, but the walk of `n` still visits it. So does a
        // clipping path: what expands of it did before `n` ([`expanded_clipping`]).
        if c.is_ruler_guide() || clip == Some(i) {
            c.walk(&mut |_| at += 1);
            continue;
        }
        let from = out.len();
        match members.remove(&c.id) {
            Some(listed) => out.extend(listed),
            None => {
                if let Some(e) = expanded_node(d, (**c).clone(), brushes, skip, out, raster) {
                    *c = Arc::new(e);
                    changed = true;
                }
            }
        }
        for (_, place) in &mut out[from..] {
            *place += at;
        }
        // Every node the walk visits, ruler guides in a sublayer too (`Node::count` leaves them out).
        c.walk(&mut |_| at += 1);
    }
    raster.knocked_out = enclosing;
    changed
}

/// Put `image`, the shadows and outer glows of the object that became `n`, below the art in `n`
/// ([`rasterfx::lay_below`]), and give `listed`, what expanded in `n`, its places in the new walk of `n`.
/// The members of one live object, such as a graph or a Live Paint group, are not grouped.
fn lay_image_below(d: &mut Document, n: &mut Node, image: Node, listed: &mut [Listed], enclosing: bool) {
    // `n` itself is the first before and after.
    let moves = listed.iter().any(|(_, place)| *place > 0);
    let mut before: Vec<*const Node> = vec![];
    if moves {
        n.walk(&mut |c| before.push(c));
    }
    if vectorcraft_tools::builder::is_live_group(n) {
        rasterfx::put_below(d, n, image);
    } else {
        rasterfx::lay_below(d, n, vec![image], enclosing);
    }
    if !moves {
        return;
    }
    // The nodes stay where they are in memory, below new groups.
    let mut after: HashMap<*const Node, usize> = HashMap::new();
    let mut at = 0;
    n.walk(&mut |c| {
        after.insert(c, at);
        at += 1;
    });
    for (_, place) in listed.iter_mut().filter(|(_, place)| *place > 0) {
        if let Some(moved) = before.get(*place).and_then(|c| after.get(c)) {
            *place = *moved;
        }
    }
}

/// Does `n`, an object in it, or the art of a symbol placed in it hold a plug-in effect that
/// expanding it draws: a visible one, the object's own or a visible fill's or stroke's, on an
/// object that expands ([`expandable`]; in a symbol's art, `in_art`, every object does), or that the
/// image of a group or layer with a raster effect draws ([`rasterizes_plugin_effect`]). A symbol's
/// art counts where an instance of it expands. `seen` holds the symbols already looked into.
fn holds_plugin_effect(d: &Document, n: &Node, in_art: bool, seen: &mut HashSet<String>, keep: &HashSet<NodeId>) -> bool {
    let mut symbols = vec![];
    let mut holds = false;
    n.walk(&mut |c| {
        if !in_art && (keep.contains(&c.id) || !expandable(c)) {
            return;
        }
        // A clipping path that expands bakes the effects of the paths in it as well. In a symbol's
        // art this walk reaches them all.
        if !in_art && let Some(clip) = c.clipping_path().filter(|clip| clip_expandable(clip, &|id| keep.contains(id))) {
            holds |= clip_holds_plugin_effect(d, clip, seen, keep);
        }
        holds |= has_own_plugin_effect(c);
        if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
            symbols.push(symbol.clone());
        }
        // The effects of a group or layer make art of the instances in it that have no effects: a color
        // adjustment reaches all of them, and geometry effects reach the ones that contribute visible art.
        if !in_art && c.children().is_some_and(|children| !children.is_empty()) {
            let around = &c.appearance.effects;
            let hidden = effects::color_map(around).is_some();
            if hidden || effects::reaches_instances(around) {
                note_member_symbols(c, hidden, false, keep, &mut symbols);
            }
        }
    });
    holds
        || (!in_art && rasterizes_plugin_effect(d, n, &mut std::collections::HashSet::new()))
        || symbols.into_iter().any(|name| {
            seen.insert(name.clone()) && d.symbols.iter().find(|s| s.name == name).is_some_and(|s| holds_plugin_effect(d, &s.art, true, seen, keep))
        })
}

/// Add to `symbols` the names of the symbols whose instances `n` holds at any depth, those of `keep` and
/// their members aside. Hidden members count with `hidden` or when they contribute to blend steps.
fn note_member_symbols(n: &Node, hidden: bool, in_blend: bool, keep: &HashSet<NodeId>, symbols: &mut Vec<String>) {
    let blend = vectorcraft_doc::live::shows_hidden_members(n, in_blend);
    for c in n.children().into_iter().flatten().filter(|c| (hidden || blend || c.visible) && !keep.contains(&c.id)) {
        if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
            symbols.push(symbol.clone());
        }
        note_member_symbols(c, hidden, blend, keep, symbols);
    }
}

/// [`holds_plugin_effect`] of target `id` of `d` where it is: one that is a clipping path, or in
/// one, expands by [`clip_expandable`].
fn target_holds_plugin_effect(d: &Document, id: NodeId, seen: &mut HashSet<String>, keep: &HashSet<NodeId>) -> bool {
    d.node(id).is_some_and(|n| match clip_place(d, id) {
        Some(ClipPlace::Clips(group)) => d.node(group).and_then(Node::clipping_path).is_some_and(|clip| {
            !keep.contains(&group) && clip_expandable(clip, &|id| keep.contains(id)) && clip_holds_plugin_effect(d, clip, seen, keep)
        }),
        Some(ClipPlace::Inside) => {
            let items = !d.parent_of(id).and_then(|p| d.node(p)).is_some_and(|p| matches!(p.kind, NodeKind::Compound { .. }));
            clip_member_expandable(n, &|id| keep.contains(id)) && clip_region_holds_plugin_effect(d, n, items, false, seen, keep)
        }
        None => holds_plugin_effect(d, n, false, seen, keep),
    })
}

/// Check the clipping region and any paint expanded as ordinary art.
fn clip_holds_plugin_effect(d: &Document, clip: &Node, seen: &mut HashSet<String>, keep: &HashSet<NodeId>) -> bool {
    clip_region_holds_plugin_effect(d, clip, true, false, seen, keep)
        || (effects::clip_paints(clip) && holds_plugin_effect(d, clip, true, seen, keep))
}

/// Does a clipping region hold a plug-in effect? Everything in a group or layer with a geometry
/// effect counts, the art that a clip group in it clips included, as that effect is baked into each
/// member. A plain group that clips by the overlap of its members has the overlap reshaped instead. The
/// effects of a path's or compound path's fills and strokes shape the region, shown or hidden; with
/// `items` unset (the paths of a compound path) they do not, nor do those of type. The effects in a
/// live object's contributing sources count when its own or an enclosing geometry effect bakes
/// its region (`bakes_region` records an enclosing effect). Everything that a Pathfinder operation
/// takes counts too ([`baked_art_holds_plugin_effect`]), as the shapes it leaves have the effects
/// baked in.
fn clip_region_holds_plugin_effect(
    d: &Document,
    clip: &Node,
    items: bool,
    bakes_region: bool,
    seen: &mut HashSet<String>,
    keep: &HashSet<NodeId>,
) -> bool {
    let compound = matches!(clip.kind, NodeKind::Compound { .. });
    let geometry = effects::has_geometry(&clip.appearance.effects);
    let bakes_region = bakes_region || geometry;
    let cut = effects::cuts_members(clip);
    // A Shaper group's first member holds its original shapes, which the operation leaves out.
    let shaper = usize::from(is_container(clip) && clip.extras().shaper.is_some());
    let blended = matches!(clip.kind, NodeKind::Blend { .. });
    let hidden = takes_hidden_source(clip, false);
    let enveloped = matches!(clip.kind, NodeKind::Envelope { .. });
    let baked = |c: &Node| (hidden || adds_to_region(clip, c, cut)) && baked_art_holds_plugin_effect(c, true, cut, hidden, blended, false, enveloped);
    let joined = !clip.clips() && clip.clips_by_overlap();
    region_takes_plugin_effect(clip, items, false)
        || ((cut || (bakes_region && vectorcraft_doc::live::is_live(clip))) && clip.children().into_iter().flatten().skip(shaper).any(|c| baked(c)))
        || (is_container(clip) && geometry && !joined && holds_plugin_effect(d, clip, true, seen, keep))
        || effects::clip_members(clip).any(|(_, c)| clip_region_holds_plugin_effect(d, c, items && !compound, bakes_region, seen, keep))
}

/// Can a hidden object in the source of live object `n` change the region that `n` adds to? The steps
/// of a blend with two or more keys can show a hidden key. The effects of a distorted Repeater measure its hidden copies.
/// With `grouped`, for an operand of a Pathfinder operation and an object in an envelope, the geometry
/// effects of `n` apply to a group of its art and measure the hidden art in it. Any other live object
/// takes only the members that [`adds_to_region`] finds. `false` for an object that is not live.
fn takes_hidden_source(n: &Node, grouped: bool) -> bool {
    match &n.kind {
        NodeKind::Blend { .. } if vectorcraft_doc::live::shows_hidden_members(n, false) => true,
        NodeKind::Repeat(r) if r.distorted() => true,
        _ => grouped && vectorcraft_doc::live::is_live(n) && effects::has_geometry(&n.appearance.effects),
    }
}

/// Does `c`, a member of `n`, add to the region that `n` adds to: a visible member, or a hidden one
/// that still shapes it, which is a path of a compound path, the clipping path of a clip group or the
/// boundary of a Repeater? A Pathfinder operation leaves out the first two when it takes `c` as an
/// `operand`.
fn adds_to_region(n: &Node, c: &Node, operand: bool) -> bool {
    c.visible
        || match &n.kind {
            NodeKind::Compound { .. } => !operand,
            NodeKind::Group { clip: true, .. } => !operand && n.clipping_path().is_some_and(|clip| std::ptr::eq(&**clip, c)),
            NodeKind::Repeat(r) => r.boundary().is_some_and(|b| std::ptr::eq(&**b, c)),
            _ => false,
        }
}

/// Does `n` have a visible plug-in effect of its own, or with `items` one on a fill or stroke, shown
/// or hidden, that shapes a clipping region? The fills and strokes of a path or compound path do; an
/// operand of a Pathfinder operation passes on those of type and of a compound shape as well. The
/// copies of a distorted Repeater also take the effects stored with it.
fn region_takes_plugin_effect(n: &Node, items: bool, operand: bool) -> bool {
    let plugin = |e: &Effect| e.visible && vectorcraft_plugins::effect::plugin_id(&e.id).is_some();
    if let NodeKind::Repeat(r) = &n.kind
        && r.distorted()
        && let vectorcraft_doc::RepeatKind::Repeater(grid) = &r.kind
        && grid.boundary_distortion.iter().any(|stored| stored.effects.iter().any(plugin))
    {
        return true;
    }
    let shapes = match n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
        NodeKind::Text(_) => operand,
        _ => operand && n.is_compound_shape(),
    };
    n.appearance.effects.iter().any(plugin) || (items && shapes && n.appearance.items.iter().any(|i| i.effects().iter().any(plugin)))
}

/// Does `n`, art that is baked into a clipping region, or anything in it that adds to the region
/// have a plug-in effect ([`region_takes_plugin_effect`])? A clip group adds its clipping path, and
/// as an `operand` of a Pathfinder operation the art it clips too. A hidden member counts only when
/// it shapes the region ([`adds_to_region`]) or with `hidden`: some live objects take it from their
/// source ([`takes_hidden_source`]), and a geometry effect on a group measures its hidden members.
/// The original shapes that a Shaper group keeps, and the source image of an Image Trace object that
/// shows its result, are not in the region. They count only in an `operand`, whose operation takes
/// every visible member, and with `originals`: under a group or layer with a geometry effect whose
/// own fills or strokes paint all its visible members. A guide counts only in the key of a blend
/// (`blended`), whose steps can be paths with the effects of the guide. The keys are not paired here,
/// so a guide that stays one in the steps counts too. `enveloped` is set for the art in an envelope.
/// The caller checks whether `n` itself is hidden.
fn baked_art_holds_plugin_effect(n: &Node, items: bool, operand: bool, hidden: bool, blended: bool, originals: bool, enveloped: bool) -> bool {
    if matches!(n.kind, NodeKind::Path { guide: true, .. }) && !blended {
        return false;
    }
    let blended = match n.kind {
        NodeKind::Blend { .. } => true,
        NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Compound { .. } => blended,
        _ => false,
    };
    let reshapes = is_container(n) && effects::has_geometry(&n.appearance.effects);
    let hidden = hidden || takes_hidden_source(n, operand || enveloped) || reshapes;
    let enveloped = enveloped || matches!(n.kind, NodeKind::Envelope { .. });
    let originals = originals || operand || (reshapes && !n.appearance.items.is_empty());
    let takes_all = operand || effects::cuts_members(n);
    let members = match &n.kind {
        NodeKind::Group { clip: true, .. } if !takes_all => n.clipping_path().map(std::slice::from_ref).unwrap_or_default(),
        NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. } if !originals => n.editing_children(),
        _ => n.children().map_or(&[][..], Vec::as_slice),
    };
    let items_of_members = items && !matches!(n.kind, NodeKind::Compound { .. });
    region_takes_plugin_effect(n, items, operand)
        || members.iter().any(|c| {
            (hidden || adds_to_region(n, c, takes_all))
                && baked_art_holds_plugin_effect(c, items_of_members, takes_all, hidden, blended, originals, enveloped)
        })
}

/// Does `n` or its drawable type path have a visible plug-in effect of its own, or on a visible fill or stroke?
fn has_own_plugin_effect(n: &Node) -> bool {
    let plugin = |e: &Effect| e.visible && vectorcraft_plugins::effect::plugin_id(&e.id).is_some();
    n.appearance.effects.iter().any(plugin)
        || n.appearance.items.iter().any(|i| i.visible() && i.effects().iter().any(plugin))
        || n.type_path_shape().is_some_and(|shape| has_own_plugin_effect(&shape))
}

/// Does a group or layer in `n` with a raster effect make an image of a visible plug-in effect
/// ([`draws_plugin_effect`])? Expansion makes the image of such a group or layer even when it, or
/// a group around it, is hidden. A group or layer that paints something and whose raster effects
/// are not all shadows and outer glows becomes one image of what it draws, so the groups and layers
/// in it make no images of their own; one that paints nothing makes no image, and its members
/// expand on their own.
fn rasterizes_plugin_effect(d: &Document, n: &Node, seen: &mut std::collections::HashSet<String>) -> bool {
    let fx = if is_container(n) { rasterfx::raster_fx(n) } else { vec![] };
    if !fx.is_empty() {
        if draws_plugin_effect(d, n, seen) {
            return true;
        }
        if !fx.iter().all(effects::RasterFx::is_below) && vectorcraft_render::painted_bounds(d, n).is_some() {
            return false;
        }
    }
    n.children().into_iter().flatten().any(|c| rasterizes_plugin_effect(d, c, seen))
}

/// Does `n`, an object the image of `n` draws in it, or the art of a symbol such an instance places,
/// have a visible plug-in effect ([`has_own_plugin_effect`])? The image leaves out a hidden object
/// in `n`, a template layer, a guide or a ruler guide, and everything in it, as the renderer does
/// with templates skipped. `seen` holds the symbols already looked into.
fn draws_plugin_effect(d: &Document, n: &Node, seen: &mut std::collections::HashSet<String>) -> bool {
    if has_own_plugin_effect(n) {
        return true;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
        && seen.insert(symbol.clone())
        && d.symbols.iter().find(|s| s.name == *symbol).is_some_and(|s| draws_plugin_effect(d, &s.art, seen))
    {
        return true;
    }
    let drawn =
        |c: &Node| c.visible && !c.is_ruler_guide() && !matches!(c.kind, NodeKind::Layer { template: true, .. } | NodeKind::Path { guide: true, .. });
    n.children().into_iter().flatten().any(|c| drawn(c) && draws_plugin_effect(d, c, seen))
}

fn expand_appearance(s: &mut Session, p: &Value) -> Result<Value> {
    expand_appearance_except(s, p, &mut Vec::new(), false, &mut EffectObjects::new())
}

/// The objects that the effects of one Expand make: those of Expand Appearance, and then those of the
/// strokes, gradient fills and pattern fills that it expands.
pub(super) struct EffectObjects {
    /// How many objects they may still make.
    pub(super) left: usize,
    /// The objects that stay as they are because their effects made more than that, and what is in them.
    pub(super) whole: HashSet<NodeId>,
    /// The objects that Expand Appearance leaves for a surrounding 3D, Pathfinder or Vector Bevel effect, and
    /// their descendants.
    pub(super) held: HashSet<NodeId>,
    /// Those of `held` that stay only for a Pathfinder or Vector Bevel effect.
    pub(super) shaped: HashSet<NodeId>,
}

impl EffectObjects {
    pub(super) fn new() -> Self {
        Self { left: vectorcraft_doc::live::max_generated(), whole: HashSet::new(), held: HashSet::new(), shaped: HashSet::new() }
    }

    /// Notes the objects of `d` that stay with what is in them: `faces` for surrounding 3D faces, and
    /// `shaped` for a surrounding Pathfinder or Vector Bevel effect.
    fn hold(&mut self, d: &Document, faces: &HashSet<NodeId>, shaped: &HashSet<NodeId>) {
        for n in faces.iter().filter_map(|id| d.node(*id)) {
            n.walk(&mut |c| {
                self.held.insert(c.id);
            });
        }
        for n in shaped.iter().filter_map(|id| d.node(*id)) {
            n.walk(&mut |c| {
                if self.held.insert(c.id) {
                    self.shaped.insert(c.id);
                }
            });
        }
    }
}

/// Object Expand keeps sampled copies with projection or visible row effects linked. The effects take from
/// `objects`, which gets the objects that stay as they are because they made too many or because a 3D,
/// Pathfinder or Vector Bevel effect around them takes their shapes.
pub(super) fn expand_appearance_except(
    s: &mut Session,
    p: &Value,
    linked: &mut Vec<NodeId>,
    select_paint: bool,
    objects: &mut EffectObjects,
) -> Result<Value> {
    const C: &str = "effect.expandAppearance";
    with_trim_param(s, p, C, |s| {
        let mut roots = edit_targets(s, p, C)?;
        let named = ["ids", "id"].iter().any(|key| p.get(*key).is_some_and(|v| !v.is_null()));
        if named {
            // Locked and hidden objects inside a named one expand with it and stay locked or hidden.
            // With `target: "contents"`, check the resolved targets that expand and any named member
            // whose compound expands. Otherwise, check each named object whose own or owner's appearance expands.
            let mut checked = appearance_roots(s, p, false)?;
            let d = &s.doc()?.doc;
            let drawn = DrawnFills::of(d);
            let expands = |n| expandable_in(&drawn, n, &[]);
            let contents = targets_contents(p)?;
            checked.retain(|id| {
                d.node(*id).is_some_and(|n| {
                    if !contents && expands(n.id) {
                        return true;
                    }
                    let owner = super::appearance_owner(d, n).id;
                    owner != n.id && expands(owner)
                })
            });
            if contents {
                checked.extend(roots.iter().copied().filter(|id| expands(*id)));
            }
            super::edit::check_editable(d, &checked, C)?;
        } else if s.doc()?.selection.target.is_none() {
            roots = expansion_targets(s, roots)?;
        }
        let (reply, inks) = noting_inks(|| expand_appearance_of(s, roots, linked, select_paint, objects));
        let mut reply = reply?;
        for note in inks.warnings() {
            append_warning(&mut reply, note);
        }
        Ok(reply)
    })
}

/// `targets` of Expand Appearance ([`edit_targets`]), with the selected objects in a compound shape in
/// place of the shape they stand for when their own appearance expands: the shape stays, and draws the
/// area of what they become.
fn expansion_targets(s: &Session, targets: Vec<NodeId>) -> Result<Vec<NodeId>> {
    let d = &s.doc()?.doc;
    if !targets.iter().any(|id| d.node(*id).is_some_and(Node::is_compound_shape)) {
        return Ok(targets);
    }
    let selected = super::edit::selected_roots(s)?;
    let in_shape = |shape: NodeId| -> Vec<NodeId> {
        let inside = |id: &NodeId| *id != shape && d.ancestry(*id).is_some_and(|up| up.contains(&shape));
        selected.iter().copied().filter(inside).collect()
    };
    let drawn = DrawnFills::of(d);
    let expanded = |shape: NodeId| {
        let members = in_shape(shape);
        let expand = !members.is_empty() && members.iter().any(|id| expandable_in(&drawn, *id, &[]));
        if expand { members } else { vec![shape] }
    };
    let shape = |id: &NodeId| d.node(*id).is_some_and(Node::is_compound_shape);
    Ok(targets.into_iter().flat_map(|id| if shape(&id) { expanded(id) } else { vec![id] }).collect())
}

/// The objects in `roots` of `d` that Expand Appearance leaves as they are because expanding them
/// would change the faces of a surrounding 3D effect ([`effects::list_face_readers`]).
pub(super) fn held_by_faces(d: &Document, roots: &[NodeId]) -> HashSet<NodeId> {
    let mut held = HashSet::new();
    let mut around = FacesAround::default();
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        // What a solid reads includes what the plane of a Rotate reads.
        for solids in [true, false] {
            let mut readers = HashSet::new();
            if around.hold(d, n.id, solids, || effects::list_face_readers(d, n, solids, &mut readers)) {
                held.extend(readers);
                break;
            }
        }
    }
    held
}

/// The objects in `roots` of `d` that Expand Appearance leaves as they are because a surrounding
/// Pathfinder or Vector Bevel effect would draw something else from their art
/// ([`effects::list_split_shapes`]). `around` is of `d`.
pub(super) fn held_by_operations(d: &Document, roots: &[NodeId], around: &mut OperationsAround) -> HashSet<NodeId> {
    let mut held = HashSet::new();
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        if let Some(taken) = around.of(d, n.id) {
            effects::list_split_shapes(d, n, taken, &mut held);
        }
    }
    held
}

/// The objects of `d` around object `id`, innermost first, out to the one that decides whether `id` shows:
/// the innermost one that is itself hidden, or else the outermost. The steps of a blend can show hidden
/// ones.
fn shown_around(d: &Document, id: NodeId) -> Vec<&Node> {
    let around: Vec<&Node> = d.ancestry(id).into_iter().flatten().filter_map(|id| d.node(id)).collect();
    let mut from = 0;
    let hidden = vectorcraft_doc::live::hidden_member_states(around.iter().copied());
    for (i, (n, in_blend)) in around.iter().zip(hidden).enumerate() {
        if !n.visible && !in_blend {
            from = i;
        }
    }
    around.into_iter().skip(from).rev().skip(1).collect()
}

/// Whether the visible 3D effects of the objects of one document build faces, each looked at once.
#[derive(Default)]
pub(super) struct FacesAround {
    builds: HashMap<NodeId, bool>,
}

impl FacesAround {
    /// Does a 3D effect on an object around object `id` of `d` build faces from what `reads` tells of?
    /// With `solids`, only one that builds solids ([`effects::is_solid_effect`]) counts. `reads` is asked
    /// only when there is such an effect. A hidden object, one in a hidden object inside the one with the
    /// effect and one in a clipping path give no faces of their own. The steps of a blend can show hidden ones.
    pub(super) fn hold(&mut self, d: &Document, id: NodeId, solids: bool, reads: impl FnOnce() -> bool) -> bool {
        self.hold_by(d, id, if solids { effects::is_solid_effect } else { effects::is_three_d }, reads)
    }

    /// [`Self::hold`] for the 3D effects whose ids `counts` picks.
    pub(super) fn hold_by(&mut self, d: &Document, id: NodeId, counts: fn(&str) -> bool, reads: impl FnOnce() -> bool) -> bool {
        let around = shown_around(d, id);
        let mut ancestors = around.iter().filter(|n| n.appearance.effects.iter().any(|e| e.visible && counts(&e.id))).peekable();
        ancestors.peek().is_some()
            && !super::flatten::in_clipping_path(d, id)
            && reads()
            && ancestors.any(|n| *self.builds.entry(n.id).or_insert_with(|| effects::builds_faces(d, n)))
    }
}

/// The Pathfinder and Vector Bevel effects of the groups and layers of one document, each looked at once.
#[derive(Default)]
pub(super) struct OperationsAround {
    taken: HashMap<NodeId, Option<effects::TakenPaint>>,
}

impl OperationsAround {
    /// What the innermost such effect that takes the shapes of object `id` of `d` takes of the fills and
    /// strokes ([`effects::taken_paint`]). A compound shape takes only the area of what is in it. A hidden
    /// object and one in a clipping path are left out as in [`FacesAround::hold`].
    fn of(&mut self, d: &Document, id: NodeId) -> Option<&effects::TakenPaint> {
        let operation = shown_around(d, id)
            .into_iter()
            .take_while(|n| !n.is_compound_shape())
            .find(|n| self.taken.entry(n.id).or_insert_with(|| effects::taken_paint(d, n)).is_some())?;
        if super::flatten::in_clipping_path(d, id) {
            return None;
        }
        self.taken.get(&operation.id)?.as_ref()
    }

    /// Does such an effect take the shapes of object `id` of `d`?
    pub(super) fn take(&mut self, d: &Document, id: NodeId) -> bool {
        self.of(d, id).is_some()
    }
}

/// Expand Appearance's error when it changes nothing: the first reason `raster` has for leaving an
/// object, followed by `held`, which indicates that an object was left to keep 3D faces, and `shaped`,
/// which indicates that one was left for a surrounding Pathfinder or Vector Bevel effect.
fn nothing_expanded(raster: &RasterBudget, held: bool, shaped: bool) -> EngineError {
    let reasons = [
        (raster.strokes_left > 0, STROKE_TOO_COMPLEX),
        (raster.patterns_left > 0, PATTERN_NESTING_LIMIT),
        (raster.effects_left > 0, EFFECT_INCOMPLETE),
        (raster.left > 0, RASTER_EFFECTS_LEFT),
        (held, FACES_LEFT),
        (shaped, SHAPES_LEFT),
    ];
    let reason = reasons.into_iter().find_map(|(applies, reason)| applies.then_some(reason));
    EngineError::Other(reason.unwrap_or("Expand Appearance: the selection has a basic appearance").into())
}

/// Bake the appearance of the target objects using the current trimming setting, keeping the
/// sampled copies `linked` lists linked. A clipping path that holds a copy linked only because it
/// adds nothing to the region expands as it does with any other symbol instance in it. `objects` is as for
/// [`expand_appearance_except`].
fn expand_appearance_of(
    s: &mut Session,
    roots: Vec<NodeId>,
    linked: &mut Vec<NodeId>,
    select_paint: bool,
    objects: &mut EffectObjects,
) -> Result<Value> {
    let doc = &s.doc()?.doc;
    // Mask art is not in the document's node index.
    let (keep, sampled_in_clip): (HashSet<_>, HashSet<_>) =
        linked.iter().copied().partition(|id| doc.node(*id).is_none_or(super::brushsym::sampled_instance_stays_linked));
    // In Safe Mode a plug-in effect draws nothing: expanding it would drop the effect and keep the
    // geometry it hasn't changed.
    if vectorcraft_plugins::safe_mode::active() {
        // A dimension selected with the art it measures is left as it is, and so is the art of a graph design in a
        // series, unless an effect of a group around it, the selected graph or series group or one inside it, draws it
        // with that group: an effect of the group's own, or a raster effect of one of its fills or strokes (the group
        // then becomes an image of all of it).
        let mut d = super::dimension::without_kept(&s.doc()?.doc, &roots);
        let draws_members = |g: &Node| g.appearance.effects.iter().any(|e| e.visible) || !rasterfx::raster_fx(g).is_empty();
        let designs: Vec<NodeId> = super::appearance::design_art_in(&d, &roots)
            .into_iter()
            .filter(|art| {
                !d.ancestry(*art).is_some_and(|up| {
                    let from = up.iter().position(|a| roots.contains(a)).unwrap_or(up.len());
                    up.get(from..up.len().saturating_sub(1)).is_some_and(|around| around.iter().filter_map(|a| d.node(*a)).any(draws_members))
                })
            })
            .collect();
        if !designs.is_empty() {
            let view = d.to_mut();
            for id in designs {
                // Art already gone (inside other art removed) needs nothing more.
                let _ = view.remove(id);
            }
        }
        let d = &*d;
        let mut seen = std::collections::HashSet::new();
        if roots.iter().any(|id| target_holds_plugin_effect(d, *id, &mut seen, &keep)) {
            return Err(EngineError::Other("Expand Appearance: a plug-in effect in the selection can't be expanded in Safe Mode".into()));
        }
    }
    let failed = vectorcraft_render::decode_failures();
    let uncut_before = uncut_strokes();
    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let contours = rasterfx::contour_counts();
    let colorized_ok = super::paint::check_colorized(&s.doc()?.doc).is_ok();
    let held = held_by_faces(&s.doc()?.doc, &roots);
    let mut shaped = held_by_operations(&s.doc()?.doc, &roots, &mut OperationsAround::default());
    shaped.retain(|id| !held.contains(id));
    let mut raster = RasterBudget { objects_left: objects.left, ..RasterBudget::new() };
    let expand = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| -> Result<(Vec<NodeId>, Vec<NodeId>)> {
        let before = d.clone();
        // The art of graph designs in the graphs and series among the roots stays as the graph draws it. A group whose
        // own effect turns it into other art as a whole (a blur, feather or inner glow makes it an image) takes its
        // art into that art, which draws it, so that art has no place to go back to.
        let mut skip = AppearanceSkip {
            other: super::appearance::design_art_in(d, &roots).into_iter().chain(held.iter().chain(&shaped).copied()).collect(),
            sampled: keep,
            sampled_in_clip,
            ..Default::default()
        };
        // A dimension selected with the art it measures keeps its own lines and label: it is out
        // of the document while the art expands.
        let lifted = super::dimension::lift(d, &roots);
        let kept = !lifted.is_empty();
        let ended = super::dimension::end_links(d, &roots);
        let brushes = vectorcraft_brush::library(d);
        let mut out = vec![];
        let threaded = super::threads::frames(d);
        let mut selected = sel.objects.clone();
        let placed_brushes = vectorcraft_flatten::outline::PlacedBrushes::name();
        let drawn = DrawnFills::of(&before);
        for id in &roots {
            let direct_clip = select_paint && matches!(clip_place(d, *id), Some(ClipPlace::Clips(_)));
            let from = out.len();
            expand_node_except(d, *id, &brushes, (Some(&drawn), &mut skip), &mut out, &mut raster);
            if direct_clip {
                selected.extend_from_slice(&out[from..]);
            }
        }
        drop(placed_brushes);
        // Art that keeps strokes of a placed file, such as that of an opacity mask, keeps their brushes.
        vectorcraft_brush::join_placed_brushes(d);
        if selected != sel.objects {
            sel.set(selected);
        }
        rasterfx::refuse_without_inks(failed)?;
        super::dimension::put_back(d, lifted);
        // A dimension whose source was replaced stays where it was, no longer linked.
        super::dimension::restore_unchanged(&before, d, ended);
        // Outlined frames of threaded text leave their threads with the text they show; type that
        // stays type under a new id takes its frame's place.
        super::threads::leave_threads(d, &threaded);
        if out.is_empty() || (kept && d.layers == before.layers) {
            return Err(nothing_expanded(&raster, !held.is_empty(), !shaped.is_empty()));
        }
        super::paint::check_colorized_kept(colorized_ok, d).map_err(|e| bad("Expand Appearance", e))?;
        let ((), fitted) = with_dropped(|| fit_made_wraps(&before, d, out.iter().copied()))?;
        raster.wrap_dropped |= fitted;
        Ok((out, skip.sampled_copies))
    };
    // The art can have other bounds than the object: effects reach past it, and an instance counts as a square.
    let expanded = edit_reporting_peer_losses(s, "Expand Appearance", |d, sel| d.keep_envelope_sources(&roots, |d| expand(d, sel)));
    objects.left = raster.objects_left;
    let d = &s.doc()?.doc;
    for n in raster.refused.iter().filter_map(|id| d.node(*id)) {
        n.walk(&mut |c| {
            objects.whole.insert(c.id);
        });
    }
    objects.hold(d, &held, &shaped);
    let ((ids, copies), peers_dropped) = expanded?;
    raster.wrap_dropped |= peers_dropped;
    linked.extend(copies);
    let mut out = json!({ "ids": ids_json(&ids) });
    // Raster effects become images rendered from the art.
    let warnings: Vec<&str> = rasterfx::undecoded_warning(failed)
        .into_iter()
        .chain(rasterfx::rasterize_band_warning(band_fallbacks))
        .chain(rasterfx::contour_warnings(contours))
        .chain(rasterfx::uncut_strokes_warning(uncut_before))
        .chain((raster.left > 0).then_some(RASTER_EFFECTS_LEFT))
        .chain((raster.strokes_left > 0).then_some(STROKES_LEFT))
        .chain((raster.patterns_left > 0).then_some(PATTERNS_LEFT))
        .chain((raster.effects_left > 0).then_some(EFFECTS_LEFT))
        .chain((!held.is_empty()).then_some(FACES_LEFT))
        .chain((!shaped.is_empty()).then_some(SHAPES_LEFT))
        .chain(raster.wrap_dropped.then_some(WRAPS_DROPPED))
        .chain(raster.blends_lost.then_some(rasterfx::BLENDS_LOST))
        .chain(raster.random_blend_refused.then_some(vectorcraft_flatten::placed::RANDOM_BLEND_REFUSED))
        .collect();
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("; "));
        out["warningDetails"] = json!(warnings);
    }
    if raster.left > 0 {
        out["rasterLeft"] = json!(raster.left);
    }
    Ok(out)
}

mod graphics;
mod offsets;

pub use offsets::OffsetRun;

#[cfg(test)]
mod three_d_source_tests;

#[cfg(test)]
pub(crate) mod tests;
