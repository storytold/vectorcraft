//! Cutter output: `cut.preview`, `cut.dryRun` and `cut.export` lay the selected paths out on a
//! cutter's media ([`vectorcraft_cut`]), and give the toolpaths with their length and time, the
//! program as text, or the program in a cutter language; `cut.machines` lists the machines a job
//! can be set up for. None of them changes the document or talks to a device. [`program`] gives the
//! Cut dialog the program it sends.
//!
//! `cut.marks` adds registration marks for print and cut on a locked top-level layer named
//! [`MARKS_LAYER`] that carries [`MARKS_KEY`]. While that layer is visible and holds marks, the cut
//! commands read the marks from where they lie: the cut follows the printed page and the program
//! searches for the marks. The layer's objects are never cut.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Anchor, AnchorKind, PathData, Point, Rect, SubPath, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_cut::marks::{self, Mark};
use vectorcraft_cut::{
    Language, Layout, Limits, MACHINES, MM_PER_PT, Machine, MarkSystem, Marks, Options, Origin, Plan, PrintAndCut, Program, Tool, Tooling,
};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, LineCap, Node, NodeId, NodeKind, StrokeAlign};

use super::edit::selected_roots;
use super::panelcmds::artboard_at;
use super::{
    CommandSpec, Result, Session, always, bad, checked_ids_param, cmd, finite_numbers, given, has_doc, index_opt, number_or, switch_or, text_param,
};

/// The name of the top-level layer `cut.marks` makes for the registration marks.
pub(crate) const MARKS_LAYER: &str = "Registration Marks";

/// The time estimate's speed by default, mm per second.
const DEFAULT_SPEED: f64 = 100.0;
/// The speeds the time estimate takes, mm per second.
const SPEED: std::ops::RangeInclusive<f64> = 1.0..=10_000.0;
/// The most program lines `cut.dryRun` gives back.
const MAX_TRANSCRIPT_LINES: usize = 10_000;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "cut.machines",
            "Cutting Machines",
            [],
            None,
            "{} the machines a cut job can be set up for (`machine` in cut.preview, cut.dryRun and cut.export); none of them has been checked on the machine itself → {machines: [{id, name, languages: [language ids, the default first; empty: no program is written for the machine yet, and a cut job for it is refused], mediaWidth?: mm (the widest cut across the media), mediaLoad?: mm (the widest media it loads, where that is wider than mediaWidth), mediaLength?: mm, fileExtension?: preferred extension for this machine, steps: {language id: mm per program step}, speed?: [min, max] the machine's own steps (absent: set on its panel), speeds?: [cm/s] the only speeds a machine with tool conditions takes, force?: [min, max] (as speed), acceleration?: [min, max] (as speed; GP-GL only), conditions?: the tool conditions a GP-GL program selects (numbered from 1), holders: the number of tool holders, tools: [tool ids, the default first], usb?: [vendor, product], network?: \"raw\" (its maker documents a raw connection to port 9100) or \"ethernet\" (a network port whose number is not documented; absent: no network port is documented), networkNotes?: what to do on the machine before a job is sent over the network, verified: false, notes}], tools: [{id, name, pen, depth?: [min, max] the blade depths a program may set, in the machine's own steps (absent: the machine does not set the tool's depth)}], languages: [{id, name, extension, setsSpeed, setsForce, setsAcceleration, setsCondition, setsBladeOffset, setsDepth}]}",
            always,
            machines
        ),
        cmd!(
            query "cut.preview",
            "Preview Cut",
            [],
            None,
            "{ids?: [object ids] (default: the selection), machine?: a cut.machines id (its languages, tools, speeds, force, acceleration and tool conditions are checked, and its media size is used where mediaWidth or mediaLength is left out), language?: \"hpgl\"|\"dmpl\"|\"gpgl\"|\"silhouetteLegacy\"|\"silhouetteCameo3\"|\"silhouetteCameo4\"|\"cammGx24\"|\"cammGxPro\" (the machine's first, else hpgl; with registration marks: the machine's first language that searches for them, else silhouetteCameo4 for the silhouette marks, cammGx24 for roland-3 and cammGxPro for roland-4, and a language that does not search for them is refused; travel starts at the language's origin, the bottom-left corner for hpgl and dmpl, the media's left edge level with the cut's lowest point for the camm languages, the top-left for the others, the first registration mark for a Silhouette language with marks, and the lower-left corner of the square around the bottom-left Roland circle for a CAMM-GL III job with marks; dmpl ends with a head-up move back to its origin, and gpgl and the Silhouette languages with a head-up move below the cut, each counted in travel), tool?: \"blade\"|\"ratchet\"|\"autoblade\"|\"deepCut\"|\"kraft\"|\"rotary\"|\"punch\"|\"pen\" (the machine's first, else blade; with a machine, only its listed tools for holder 1), toolSpeed?: the machine's own speed steps (cm/s for a machine with tool conditions; HP-GL and GP-GL languages; within the machine's range and, with tool conditions, one of its speeds, else from 1 to 255; left out: set on the panel), toolForce?: force steps (HP-GL and GP-GL languages; as toolSpeed, except without a machine Silhouette languages take 1 to 33; in gpgl only with toolAcceleration), toolAcceleration?: acceleration steps (gpgl only, with toolForce; as toolSpeed), toolCondition?: the machine's tool condition to cut with (gpgl only; from 1 to the machine's conditions, else from 1 to 8; the speed, force and acceleration given are set on it; left out: the one selected on the machine), bladeOffset?: mm (HP-GL and Silhouette languages, not with a pen; from 0 to 2; omitted: HP-GL keeps the panel setting and Silhouette uses 0.9), toolDepth?: blade depth in the machine's own steps (silhouetteCameo3 and silhouetteCameo4 only, for a tool with a depth range in cut.machines: autoblade 1 to 10; the ratchet, deepCut and kraft blades are adjusted by hand; left out: the machine keeps its own), tolerance?: mm (0.05; from 0.005 to 1; how far a flattened curve may lie from the curve on the media), origin?: \"corner\"|\"center\" (corner; the point of the laid-out design's box that position places), position?: [x, y] mm from the media's top-left corner (x right and y down; default [0, 0]), scale?: 1 (from 0.01 to 100), rotation?: degrees clockwise (0; from -360 to 360), mirrorHorizontal?: false, mirrorVertical?: false, copies?: 1 (from 1 to 1000), columns?: copies in a row (default: every copy in one row; from 1 to 1000), spacing?: mm between copies (5; from 0 to 10000), passes?: 1 (from 1 to 10), overcut?: mm past sharp corners (0; from 0 to 2), mediaWidth?: mm (from 1 to 100000, at most the machine's mediaLoad, else its mediaWidth, and the cut is still held to its mediaWidth; unchecked when left out without a machine), mediaLength?: mm (from 1 to 100000, at most the machine's mediaLength; unchecked when left out without a machine), maxPasses?: the most passes the machine takes (from 1 to 10; unchecked when left out), maxOvercut?: the largest overcut the machine takes in mm (from 0 to 2; unchecked when left out), speed?: mm per second for the time estimate (100; from 1 to 10000)} how the visible paths among the objects would be cut, laid out on the media; changes nothing → {paths: [[[x, y]…]…] the toolpaths in cut order (document points; each pass and the overcut included), travel: [[[x, y], [x, y]]…] the head-up moves (document points), mediaPaths and mediaTravel: the same in media mm (with registration marks, from registration.origin), pathCount, cutLength: mm, travelLength: mm, seconds, bounds: [x0, y0, x1, y1] mm from the media's top-left corner, or with registration marks from registration.origin, mediaWidth?: mm, mediaLength?: mm (given, or the machine's), language, registration: {system, origin: [x, y] mm from the artboard's top-left corner (the first mark's top-left corner for square and corner layouts; the lower-left corner of the box around the bottom-left circle for circle layouts), width: mm, length: mm}, or null without registration marks, warnings}",
            has_doc,
            preview
        ),
        cmd!(
            query "cut.dryRun",
            "Dry Run Cut",
            [],
            None,
            "{…the keys of cut.preview} the program cut.export would write for the visible paths among the objects, as text, one command per line without its line ending; nothing is written or sent → {language, transcript: [lines] (at most 10,000), lines: the program's line count, bytes, pathCount, cutLength: mm, seconds, warnings}",
            has_doc,
            dry_run
        ),
        cmd!(
            "cut.export",
            "Export Cut File",
            [],
            None,
            "{path?: the file to write (without it the bytes come back as dataBase64), acknowledgeLoss?: bool (with path: write over the file the document was read from although reading it left things out), …the keys of cut.preview} writes the cut of the visible paths among the objects as a cutter program in its language, refusing a job whose coordinates, rounded to the language's units, fall outside the media's width or length; changes nothing in the document. With registration marks the program searches for them before it cuts → {path?, dataBase64?, language, bytes, waitAtByte?: with registration marks in a Silhouette language, how many bytes go to the machine before it searches for them (a sender waits for the marks to be found before sending the rest), pathCount, cutLength: mm, seconds, warnings}",
            has_doc,
            export
        ),
        cmd!(
            "cut.marks",
            "Add Registration Marks",
            ["Object", "Cutting"],
            None,
            "{system?: \"silhouette\"|\"silhouette-4\"|\"roland-3\"|\"roland-4\" (silhouette: a 5 mm filled square at the top-left corner and 20 mm corner marks at the top-right and bottom-left; silhouette-4: 20 mm corner marks at all four corners, for machines with a four-mark search; roland-3: 10 mm filled circles at the bottom-left, bottom-right and top-left, for the Roland GX-24; roland-4: 10 mm filled circles at all four corners, for the Roland GX-300 to GX-640; the roland circles have not been tried on a machine), margin?: mm from each artboard edge to the marks (10; from 0.25 to 100), artboard?: index (default the active artboard)} adds registration marks for print and cut around the artboard, in [Registration], on the locked top-level marks layer this command made, or on a new layer named Registration Marks above the others when there is none (another layer of that name is left alone and cut as art); everything on the marks layer, not only the marks, is replaced, and the layer is locked, shown, printed and not a template, as one undo step; no step is made only when the layer is already locked, shown, printed, not a template, not clipping, at full opacity in the Normal blending mode without an enabled opacity mask, effects, or a drawn fill or stroke of its own, kept for the same artboard, and holds the same marks. While that layer is visible and holds marks, cut.preview, cut.dryRun and cut.export cut the art where it lies on the marks' artboard (the one they were put around while it still holds them), measured from the marks' origin, never cut the marks, and refuse layout keys set to anything but their defaults and art outside the marks; moving the marks moves the registration, and deleting them or hiding the layer clears it; a marks layer moved inside another layer, or a second one such as a duplicate, is an error in this command and the cut commands → {layer: id, ids, system, origin: [x, y] mm from the artboard's top-left corner (the first mark's top-left corner, or for roland the bottom-left corner of the square around the bottom-left circle), width: mm between the marks across, length: mm between the marks down (for roland, between the circles' centers), changed}",
            has_doc,
            add_marks
        ),
    ]
}

/// A machine as `cut.machines` lists it.
fn machine_json(m: &Machine) -> Value {
    let mut out = json!({
        "id": m.id,
        "name": m.name,
        "languages": m.languages.iter().map(|l| l.id()).collect::<Vec<_>>(),
        "steps": m.languages.iter().map(|l| (l.id().to_string(), json!(l.step_mm()))).collect::<serde_json::Map<_, _>>(),
        "tools": m.tools.iter().map(|t| t.id()).collect::<Vec<_>>(),
        "holders": m.holders,
        "verified": m.verified,
        "notes": m.notes,
    });
    let range = |r: &std::ops::RangeInclusive<u32>| json!([r.start(), r.end()]);
    for (key, value) in [
        ("mediaWidth", m.media_width_mm.map(|v| json!(v))),
        ("mediaLoad", m.media_load_mm.map(|v| json!(v))),
        ("mediaLength", m.media_length_mm.map(|v| json!(v))),
        ("fileExtension", m.file_extension.map(|extension| json!(extension))),
        ("speed", m.speed.as_ref().map(range)),
        ("speeds", m.conditions.map(|c| json!(c.speeds))),
        ("force", m.force.as_ref().map(range)),
        ("acceleration", m.conditions.map(|c| range(&c.acceleration))),
        ("conditions", m.conditions.map(|c| json!(c.count))),
        ("usb", m.usb.map(|(v, p)| json!([v, p]))),
        ("network", m.network.map(|n| json!(n.id()))),
        ("networkNotes", (!m.network_notes.is_empty()).then(|| json!(m.network_notes))),
    ] {
        if let Some(value) = value {
            out[key] = value;
        }
    }
    out
}

fn machines(_: &mut Session, _: &Value) -> Result<Value> {
    let tools: Vec<Value> = Tool::ALL
        .iter()
        .map(|t| {
            let mut tool = json!({"id": t.id(), "name": t.name(), "pen": t.is_pen()});
            if let Some(depth) = t.depth() {
                tool["depth"] = json!([depth.start(), depth.end()]);
            }
            tool
        })
        .collect();
    let languages: Vec<Value> = Language::ALL
        .iter()
        .map(|l| {
            json!({
                "id": l.id(),
                "name": l.name(),
                "extension": l.extension(),
                "setsSpeed": l.sets_speed(),
                "setsForce": l.sets_force(),
                "setsAcceleration": l.sets_acceleration(),
                "setsCondition": l.sets_condition(),
                "setsBladeOffset": l.sets_blade_offset(),
                "setsDepth": l.sets_depth(),
            })
        })
        .collect();
    Ok(json!({"machines": MACHINES.iter().map(machine_json).collect::<Vec<_>>(), "tools": tools, "languages": languages}))
}

/// The data key ([`vectorcraft_doc::ObjectAttributes::data`]) that marks the layer `cut.marks`
/// made, its value the id of the artboard the marks were put around. A layer the user named
/// [`MARKS_LAYER`] without it is ordinary art.
pub(crate) const MARKS_KEY: &str = "vectorcraft-registration-marks";

/// The value of [`MARKS_KEY`] on `node`, when it is a layer that carries the key.
pub(super) fn marks_value(node: &Node) -> Option<&str> {
    if !matches!(node.kind, NodeKind::Layer { .. }) {
        return None;
    }
    let attrs = node.extras().attrs.as_deref()?;
    attrs.data.iter().find(|(k, _)| k == MARKS_KEY).map(|(_, v)| v.as_str())
}

/// The id of the artboard `layer` holds registration marks for, when `layer` is the marks layer
/// and the key's value is an artboard id.
fn marks_artboard(layer: &Node) -> Option<u32> {
    marks_value(layer)?.parse().ok()
}

/// The error for a document [`has_nested_marks`] finds.
pub(super) const NESTED_MARKS: &str = "the Registration Marks layer is inside another layer: move it back to the top level";

/// Whether a layer that carries [`MARKS_KEY`] lies inside another layer of `d`.
pub(super) fn has_nested_marks(d: &Document) -> bool {
    let mut nested = false;
    d.walk(|n| nested |= marks_value(n).is_some() && !d.layers.iter().any(|l| l.id == n.id));
    nested
}

/// The layer that `cut.marks` made: the layer that carries [`MARKS_KEY`], whatever its value. An
/// error when such a layer lies inside another layer, or when more than one carries the key (a
/// duplicated marks layer), since the cut could not tell which marks to follow and to leave uncut.
fn marks_layer(d: &Document, cmd: &str) -> Result<Option<NodeId>> {
    let (mut found, mut count) = (None, 0usize);
    d.walk(|n| {
        if marks_value(n).is_some() {
            count += 1;
            found = Some(n.id);
        }
    });
    if has_nested_marks(d) {
        return Err(bad(cmd, NESTED_MARKS));
    }
    if count > 1 {
        return Err(bad(cmd, "the document has more than one Registration Marks layer made by Add Registration Marks: delete the extra ones"));
    }
    Ok(found)
}

/// The index of the view's active artboard: when the document no longer has it, the artboard the
/// document opened on, else the first.
pub(super) fn active_artboard(st: &crate::DocState) -> usize {
    let d = &st.doc;
    let at = |id: Option<u32>| id.and_then(|id| d.artboards.iter().position(|a| a.id == id));
    at(st.active_artboard).or_else(|| at(d.opened_artboard)).unwrap_or(0)
}

/// Page millimeters on the page at `origin` (points) to document points.
fn page_point(origin: Point, (x, y): (f64, f64)) -> Point {
    Point::new(origin.x + x / MM_PER_PT, origin.y + y / MM_PER_PT)
}

/// `mark` as a path on the page at `origin`: a square or circle filled in Registration, a corner
/// stroked in it, so that the marks print on every plate.
fn mark_node(id: NodeId, origin: Point, mark: &Mark) -> Node {
    let mut n = match mark {
        Mark::Square([x0, y0, x1, y1]) => Node::path(
            id,
            shapes::rectangle(Rect::from_points(page_point(origin, (*x0, *y0)), page_point(origin, (*x1, *y1)))),
            Appearance::basic(Paint::registration(), Paint::None, 0.0),
        ),
        Mark::Circle(_) => {
            let [x0, y0, x1, y1] = mark.bounds();
            Node::path(
                id,
                shapes::ellipse(Rect::from_points(page_point(origin, (x0, y0)), page_point(origin, (x1, y1)))),
                Appearance::basic(Paint::registration(), Paint::None, 0.0),
            )
        }
        Mark::Corner(pts) => {
            let anchors = pts.iter().map(|&p| Anchor::corner(page_point(origin, p))).collect();
            Node::path(
                id,
                PathData::single(SubPath::new(anchors, false)),
                Appearance::basic(Paint::None, Paint::registration(), marks::STROKE_MM / MM_PER_PT),
            )
        }
    };
    n.name = Some("Registration Mark".into());
    n
}

fn add_marks(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.marks";
    let system = match text_param(p, "system", C)? {
        None => MarkSystem::default(),
        Some(id) => MarkSystem::from_id(id).ok_or_else(|| {
            let ids: Vec<String> = MarkSystem::ALL.iter().map(|m| format!("{:?}", m.id())).collect();
            bad(C, format!("`system` must be one of {}, not {id:?}", ids.join(", ")))
        })?,
    };
    let margin = number_or(p, "margin", marks::DEFAULT_MARGIN_MM, C)?;
    let st = s.doc()?;
    if st.doc.artboards.is_empty() {
        return Err(bad(C, "the document has no artboards"));
    }
    let given = artboard_at(&st.doc, p, "artboard", C)?;
    let index = given.unwrap_or_else(|| active_artboard(st));
    let Some((board, board_id)) = st.doc.artboards.get(index).map(|a| (a.rect, a.id)) else { return Err(bad(C, "no such artboard")) };
    let wanted = Marks::on_page(system, board.width() * MM_PER_PT, board.height() * MM_PER_PT, margin).map_err(|e| bad(C, e.to_string()))?;
    if given.is_none() {
        s.note_journal("artboard", json!(index));
    }
    let reply = |layer: NodeId, ids: &[NodeId], changed: bool| {
        json!({
            "layer": layer.0,
            "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(),
            "system": system.id(),
            "origin": [wanted.origin_mm().0, wanted.origin_mm().1],
            "width": wanted.width_mm(),
            "length": wanted.length_mm(),
            "changed": changed,
        })
    };
    let origin = board.origin();
    let d = &s.doc()?.doc;
    let existing = marks_layer(d, C)?;
    // The same marks for the same artboard already on a locked, shown and printed layer without
    // clipping or altered appearance: nothing to do.
    if let Some(layer) = existing.and_then(|id| d.node(id)).filter(|l| {
        l.locked
            && l.visible
            && marks_artboard(l) == Some(board_id)
            && matches!(l.kind, NodeKind::Layer { clip: false, printable: true, template: false, .. })
            && l.opacity == 1.0
            && l.blend == BlendMode::Normal
            && l.extras().mask.as_ref().is_none_or(|m| m.disabled)
            && !has_effects(&l.appearance)
            && !paints_own(&l.appearance)
    }) {
        // Every part of each mark but its id: a mark altered in any way is put back.
        let current = layer.children().map(|c| c.iter().map(|n| Node { id: NodeId(0), ..(**n).clone() }).collect::<Vec<_>>());
        let new: Vec<_> = wanted.marks().iter().map(|m| mark_node(NodeId(0), origin, m)).collect();
        if current.as_ref() == Some(&new) {
            let ids: Vec<NodeId> = layer.children().into_iter().flatten().map(|n| n.id).collect();
            return Ok(reply(layer.id, &ids, false));
        }
    }
    let (layer, ids) = s.edit("Add Registration Marks", |d, _| {
        let layer = existing.unwrap_or_else(|| d.add_layer(Some(MARKS_LAYER)));
        let nodes: Vec<Arc<Node>> = wanted.marks().iter().map(|m| Arc::new(mark_node(d.alloc_id(), origin, m))).collect();
        let ids: Vec<NodeId> = nodes.iter().map(|n| n.id).collect();
        let Some(n) = d.node_mut(layer) else { return Err(bad(C, "the registration marks layer is gone")) };
        n.locked = true;
        n.visible = true;
        if let NodeKind::Layer { printable, template, .. } = &mut n.kind {
            *printable = true;
            *template = false;
        }
        n.edit_attrs(|a| match a.data.iter_mut().find(|(k, _)| k == MARKS_KEY) {
            Some((_, v)) => *v = board_id.to_string(),
            None => a.data.push((MARKS_KEY.to_string(), board_id.to_string())),
        });
        n.set_clips(false);
        n.opacity = 1.0;
        n.blend = BlendMode::Normal;
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            m.disabled = true;
        }
        // The layer's own fills, strokes and effects would paint over the marks.
        n.appearance = Appearance::default().into();
        if let Some(children) = n.children_mut() {
            *children = nodes;
        }
        Ok((layer, ids))
    })?;
    Ok(reply(layer, &ids, true))
}

/// Whether `paint` puts ink on the page: a solid color with some ink in it, at a tint above 0%.
fn deposits_ink(paint: &Paint) -> bool {
    matches!(paint, Paint::Solid { color, tint, .. } if *tint > 0.0 && color.to_cmyk().iter().any(|&ink| ink > 0.0))
}

/// Whether `appearance` or any of its fills and strokes has an effect.
fn has_effects(appearance: &Appearance) -> bool {
    !appearance.effects.is_empty()
        || appearance.items.iter().any(|i| match i {
            AppearanceItem::Fill(f) => !f.effects.is_empty(),
            AppearanceItem::Stroke(s) => !s.effects.is_empty(),
        })
}

/// Whether a layer with `appearance` paints a fill or stroke of its own over the shapes of its
/// contents.
fn paints_own(appearance: &Appearance) -> bool {
    appearance.has_drawn_fill() || appearance.has_drawn_stroke()
}

/// The registration marks the document's marks layer `marks` ([`marks_layer`]) holds, with the
/// page they lie on, when the layer is visible and holds any. An error when it holds anything but
/// 3 or 4 marks on one artboard.
fn print_and_cut(d: &Document, marks: Option<NodeId>, cmd: &str) -> Result<Option<PrintAndCut>> {
    let Some(layer) = marks.filter(|&id| d.is_visible(id)).and_then(|id| d.node(id)) else { return Ok(None) };
    let children = layer.children().map(Vec::as_slice).unwrap_or_default();
    if children.is_empty() {
        return Ok(None);
    }
    // Print leaves out a non-printing or template layer: the sheet would have no marks to find.
    if matches!(layer.kind, NodeKind::Layer { printable: false, .. } | NodeKind::Layer { template: true, .. }) {
        return Err(bad(cmd, "the Registration Marks layer does not print: make it printable and not a template, or hide it to cut without marks"));
    }
    if matches!(layer.kind, NodeKind::Layer { clip: true, .. }) {
        return Err(bad(cmd, "the Registration Marks layer has a clipping mask, which changes the printed marks"));
    }
    if layer.opacity == 0.0 {
        return Err(bad(cmd, "the Registration Marks layer has zero opacity"));
    }
    if layer.opacity != 1.0 {
        return Err(bad(cmd, "the Registration Marks layer must be at full opacity"));
    }
    if layer.blend != BlendMode::Normal {
        return Err(bad(cmd, "the Registration Marks layer must use the Normal blending mode"));
    }
    if layer.extras().mask.as_ref().is_some_and(|m| !m.disabled) {
        return Err(bad(cmd, "the Registration Marks layer has an opacity mask, which changes the printed marks"));
    }
    if has_effects(&layer.appearance) {
        return Err(bad(cmd, "the Registration Marks layer has an effect, which changes the printed marks"));
    }
    if paints_own(&layer.appearance) {
        return Err(bad(cmd, "the Registration Marks layer has a fill or stroke of its own, which changes the printed marks"));
    }
    let mut found = Vec::with_capacity(children.len());
    // The width of each mark's widest printed stroke, mm: a square's is 0.
    let mut strokes_mm = Vec::with_capacity(children.len());
    for child in children {
        match &child.kind {
            NodeKind::Path { path, guide: false, .. } if child.visible => {
                if child.opacity == 0.0 {
                    return Err(bad(cmd, "a registration mark has zero opacity"));
                }
                if child.opacity != 1.0 {
                    return Err(bad(cmd, "a registration mark must be painted with a solid color at full opacity"));
                }
                if child.blend != BlendMode::Normal {
                    return Err(bad(cmd, "a registration mark must use the Normal blending mode"));
                }
                if child.extras().mask.as_ref().is_some_and(|m| !m.disabled) {
                    return Err(bad(cmd, "a registration mark has an opacity mask, which changes the printed mark"));
                }
                let [sp] = path.subpaths.as_slice() else {
                    return Err(bad(cmd, "a registration mark must have a single subpath"));
                };
                // A closed path with handles can only be a circle; every other mark has none.
                let curved = sp.closed && sp.anchors.iter().any(|a| a.h_in != a.p || a.h_out != a.p);
                let finite = |p: Point| p.x.is_finite() && p.y.is_finite();
                if sp.anchors.iter().any(|a| !finite(a.p) || !finite(a.h_in) || !finite(a.h_out))
                    || (!curved && sp.anchors.iter().any(|a| a.kind != AnchorKind::Corner || a.h_in != a.p || a.h_out != a.p))
                {
                    return Err(bad(cmd, "a registration mark must have finite corner anchors without handles, or be a circle"));
                }
                if has_effects(&child.appearance) {
                    return Err(bad(cmd, "a registration mark has an effect, which changes the printed mark"));
                }
                // The checks of a filled mark, a square or a circle: `shape` names it.
                let filled = |shape: &str| -> Result<()> {
                    if !child.appearance.has_drawn_fill() {
                        return Err(bad(cmd, format!("a registration {shape} has no visible fill")));
                    }
                    let fills = || {
                        child.appearance.items.iter().filter_map(|i| match i {
                            AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() => Some(f),
                            _ => None,
                        })
                    };
                    if fills().any(|f| !matches!(f.paint, Paint::Solid { .. }) || f.opacity != 1.0) {
                        return Err(bad(cmd, "a registration mark must be painted with a solid color at full opacity"));
                    }
                    if fills().any(|f| !deposits_ink(&f.paint)) {
                        return Err(bad(cmd, "a registration mark must be painted with a color that prints ink, at a tint above 0%"));
                    }
                    if fills().any(|f| f.blend != BlendMode::Normal) {
                        return Err(bad(cmd, "a registration mark's fill must use the Normal blending mode"));
                    }
                    if child.appearance.has_drawn_stroke() {
                        return Err(bad(cmd, format!("a registration {shape} has a visible stroke, which changes its printed size")));
                    }
                    Ok(())
                };
                let contiguous = sp.anchors.contiguous();
                let mut anchors = contiguous.as_ref();
                // Only straight squares may repeat the closing anchor; circles must validate every handle.
                if !curved && sp.closed && anchors.len() == 5 && anchors[4].p == anchors[0].p {
                    anchors = &anchors[..4];
                }
                let mark = if curved {
                    filled("circle")?;
                    let Some(b) = path.bounds() else { return Err(bad(cmd, "a registration mark has no outline")) };
                    let center = Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
                    let r = marks::CIRCLE_RADIUS_MM / MM_PER_PT;
                    let drawn = shapes::ellipse(Rect::new(center.x - r, center.y - r, center.x + r, center.y + r));
                    let want: Vec<Anchor> = drawn.subpaths.iter().flat_map(|s| s.anchors.contiguous().as_ref().to_vec()).collect();
                    let near = |a: Point, b: Point| (a.x - b.x).abs() * MM_PER_PT <= 0.01 && (a.y - b.y).abs() * MM_PER_PT <= 0.01;
                    // Accept a rotated starting anchor or reversed traversal of the same circle.
                    let count = want.len();
                    let same_circle = anchors.len() == count
                        && (0..count).any(|start| {
                            [false, true].into_iter().any(|reverse| {
                                anchors.iter().enumerate().all(|(i, anchor)| {
                                    let index = if reverse { (start + count - i) % count } else { (start + i) % count };
                                    let expected = &want[index];
                                    let (incoming, outgoing) =
                                        if reverse { (expected.h_out, expected.h_in) } else { (expected.h_in, expected.h_out) };
                                    near(anchor.p, expected.p) && near(anchor.h_in, incoming) && near(anchor.h_out, outgoing)
                                })
                            })
                        });
                    if !same_circle {
                        return Err(bad(
                            cmd,
                            "a registration circle must be a 10 mm circle with four anchors, as Add Registration Marks draws it, within 0.01 mm",
                        ));
                    }
                    strokes_mm.push(0.0);
                    Mark::Circle((center.x, center.y))
                } else if sp.closed && anchors.len() == 4 {
                    filled("square")?;
                    let Some(b) = path.bounds() else { return Err(bad(cmd, "a registration mark has no outline")) };
                    let corners = [Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)];
                    let near = |a: Point, b: Point| (a.x - b.x).abs() * MM_PER_PT <= 0.01 && (a.y - b.y).abs() * MM_PER_PT <= 0.01;
                    if !corners.iter().all(|&p| anchors.iter().filter(|a| near(a.p, p)).count() == 1)
                        || !(0..4).all(|i| {
                            let (a, b) = (anchors[i].p, anchors[(i + 1) % 4].p);
                            (a.x - b.x).abs() * MM_PER_PT <= 0.01 || (a.y - b.y).abs() * MM_PER_PT <= 0.01
                        })
                    {
                        return Err(bad(cmd, "a registration square must have four axis-aligned sides"));
                    }
                    strokes_mm.push(0.0);
                    Mark::Square([b.x0, b.y0, b.x1, b.y1])
                } else if !sp.closed && anchors.len() == 3 {
                    if child.appearance.has_drawn_fill() {
                        return Err(bad(cmd, "a registration corner has a visible fill, which changes its printed shape"));
                    }
                    if !child.appearance.has_drawn_stroke() {
                        return Err(bad(cmd, "a registration corner has no visible stroke with positive width"));
                    }
                    if child.appearance.painted_strokes().any(|s| !matches!(s.paint, Paint::Solid { .. }) || s.opacity != 1.0) {
                        return Err(bad(cmd, "a registration mark must be painted with a solid color at full opacity"));
                    }
                    if child.appearance.painted_strokes().any(|s| !deposits_ink(&s.paint)) {
                        return Err(bad(cmd, "a registration mark must be painted with a color that prints ink, at a tint above 0%"));
                    }
                    if child.appearance.painted_strokes().any(|s| s.blend != BlendMode::Normal) {
                        return Err(bad(cmd, "a registration mark's stroke must use the Normal blending mode"));
                    }
                    if child.appearance.painted_strokes().any(|s| s.start_arrow.is_some() || s.end_arrow.is_some()) {
                        return Err(bad(cmd, "a registration corner has a stroke with arrowheads, which change its printed shape"));
                    }
                    if child.appearance.painted_strokes().any(|s| s.cap != LineCap::Butt) {
                        return Err(bad(cmd, "a registration corner must have a stroke with butt caps"));
                    }
                    if child.appearance.painted_strokes().any(|s| s.align != StrokeAlign::Center) {
                        return Err(bad(cmd, "a registration corner must have a centered stroke"));
                    }
                    if child
                        .appearance
                        .painted_strokes()
                        .filter(|s| s.width > 0.0 && s.opacity > 0.0)
                        .any(|s| !s.width.is_finite() || (s.width - marks::STROKE_MM / MM_PER_PT).abs() * MM_PER_PT > 0.01)
                    {
                        return Err(bad(cmd, "a registration corner must have a 0.5 mm stroke width"));
                    }
                    if child
                        .appearance
                        .painted_strokes()
                        .any(|s| s.dash.as_ref().is_some_and(|d| d.is_dashed()) || s.profile.is_some() || s.brush.is_some())
                    {
                        return Err(bad(cmd, "a registration corner must have a solid stroke: no dashes, width profile or brush"));
                    }
                    strokes_mm.push(child.appearance.painted_strokes().map(|s| s.width.max(0.0) * MM_PER_PT).fold(0.0, f64::max));
                    Mark::Corner([(anchors[0].p.x, anchors[0].p.y), (anchors[1].p.x, anchors[1].p.y), (anchors[2].p.x, anchors[2].p.y)])
                } else {
                    return Err(bad(cmd, "a registration mark must be a closed four-anchor square or circle, or an open three-anchor corner"));
                };
                found.push(mark);
            }
            NodeKind::Path { guide: true, .. } => return Err(bad(cmd, "a registration mark is a guide, which does not print")),
            _ => return Err(bad(cmd, "the registration marks layer may hold only visible paths: the marks")),
        }
    }
    let all = found
        .iter()
        .zip(&strokes_mm)
        .map(|(mark, stroke_mm)| {
            let b = mark.bounds();
            let r = Rect::new(b[0], b[1], b[2], b[3]);
            match mark {
                Mark::Square(_) => r,
                Mark::Circle((x, y)) => {
                    // These centers are still in document points; Mark::bounds uses millimeters.
                    let radius = marks::CIRCLE_RADIUS_MM / MM_PER_PT;
                    Rect::new(x - radius, y - radius, x + radius, y + radius)
                }
                Mark::Corner(_) => {
                    let half_stroke = stroke_mm / MM_PER_PT / 2.0;
                    r.inflate(half_stroke, half_stroke)
                }
            }
        })
        .reduce(|a, b| a.union(b))
        .unwrap_or_default();
    // A mark on an artboard's edge is on it: `Rect::contains` leaves out the right and bottom edges.
    let on = |r: &Rect| {
        let r = r.inflate(1e-6, 1e-6);
        r.contains(Point::new(all.x0, all.y0)) && r.contains(Point::new(all.x1, all.y1))
    };
    // The page is the artboard the marks were put around while it still holds them; else, of
    // nested artboards that hold the marks, the smallest.
    let chosen = marks_artboard(layer).and_then(|id| d.artboards.iter().find(|a| a.id == id)).map(|a| a.rect).filter(on);
    let Some(page) = chosen.or_else(|| d.artboards.iter().map(|a| a.rect).filter(on).min_by(|a, b| a.area().total_cmp(&b.area()))) else {
        return Err(bad(cmd, "the registration marks do not lie on one artboard: move them onto the artboard that is printed"));
    };
    let mm = |(x, y): (f64, f64)| ((x - page.x0) * MM_PER_PT, (y - page.y0) * MM_PER_PT);
    let found: Vec<Mark> = found
        .iter()
        .map(|mark| match mark {
            Mark::Square([x0, y0, x1, y1]) => {
                let (x0, y0) = mm((*x0, *y0));
                let (x1, y1) = mm((*x1, *y1));
                Mark::Square([x0, y0, x1, y1])
            }
            Mark::Corner(pts) => Mark::Corner(pts.map(mm)),
            Mark::Circle(center) => Mark::Circle(mm(*center)),
        })
        .collect();
    let marks = Marks::from_stroked_marks(&found, &strokes_mm).map_err(|e| bad(cmd, e.to_string()))?;
    Ok(Some(PrintAndCut { page_origin_pt: (page.x0, page.y0), marks }))
}

fn preview(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.preview";
    let (plan, speed) = planned(s, p, C)?;
    vectorcraft_cut::check_rounded_fit(&plan).map_err(|e| bad(C, e.to_string()))?;
    let to_doc = |&(x, y): &(f64, f64)| {
        let q = plan.to_document * craft_geom::Point::new(x, y);
        json!([round(q.x), round(q.y)])
    };
    let on_media = |&(x, y): &(f64, f64)| json!([round(x), round(y)]);
    let paths: Vec<Value> = plan.toolpaths.iter().map(|path| Value::Array(path.iter().map(to_doc).collect())).collect();
    let moves = plan.travel_in(plan.language);
    let travel: Vec<Value> = moves.iter().map(|m| json!([to_doc(&m[0]), to_doc(&m[1])])).collect();
    let media_paths: Vec<Value> = plan.toolpaths.iter().map(|path| Value::Array(path.iter().map(on_media).collect())).collect();
    let media_travel: Vec<Value> = moves.iter().map(|m| json!([on_media(&m[0]), on_media(&m[1])])).collect();
    let mut out = json!({
        "paths": paths,
        "travel": travel,
        "mediaPaths": media_paths,
        "mediaTravel": media_travel,
        "pathCount": plan.path_count,
        "cutLength": round(plan.cut_length_mm),
        "travelLength": round(plan.travel_length_in(plan.language)),
        "seconds": round(plan.estimated_seconds(speed, plan.language)),
        "bounds": plan.bounds_mm.map(round),
        "language": plan.language.id(),
        "registration": plan.marks.map(|m| json!({
            "system": m.system().id(),
            "origin": [round(m.origin_mm().0), round(m.origin_mm().1)],
            "width": round(m.width_mm()),
            "length": round(m.length_mm()),
        })),
        "warnings": plan.warnings,
    });
    if let Some(w) = plan.media_width_mm {
        out["mediaWidth"] = json!(w);
    }
    if let Some(l) = plan.media_length_mm {
        out["mediaLength"] = json!(l);
    }
    Ok(out)
}

fn dry_run(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.dryRun";
    let (mut plan, speed) = planned(s, p, C)?;
    let (program, warnings) = vectorcraft_cut::program(&plan).map_err(|e| bad(C, e.to_string()))?;
    add_warnings(&mut plan, warnings);
    let mut transcript = program.transcript();
    // A CAMM-GL III command carries the CR of its CR LF line ending.
    for line in &mut transcript {
        if line.ends_with('\r') {
            line.pop();
        }
    }
    let lines = transcript.len();
    transcript.truncate(MAX_TRANSCRIPT_LINES);
    Ok(json!({
        "language": plan.language.id(),
        "transcript": transcript,
        "lines": lines,
        "bytes": program.to_stream().len(),
        "pathCount": plan.path_count,
        "cutLength": round(plan.cut_length_mm),
        "seconds": round(plan.estimated_seconds(speed, plan.language)),
        "warnings": plan.warnings,
    }))
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.export";
    let path = text_param(p, "path", C)?;
    if path.is_some_and(str::is_empty) {
        return Err(bad(C, "`path` is empty"));
    }
    if let Some(path) = path {
        // Writing over the file the document was read from would lose what reading it left out.
        super::fileio::check_not_lossy_overwrite(s.doc()?, path, p, C)?;
    }
    let (mut plan, speed) = planned(s, p, C)?;
    let (program, warnings) = vectorcraft_cut::program(&plan).map_err(|e| bad(C, e.to_string()))?;
    add_warnings(&mut plan, warnings);
    let bytes = program.to_stream();
    let mut out = json!({
        "language": plan.language.id(),
        "bytes": bytes.len(),
        "pathCount": plan.path_count,
        "cutLength": round(plan.cut_length_mm),
        "seconds": round(plan.estimated_seconds(speed, plan.language)),
        "warnings": plan.warnings,
    });
    if let Some(at) = vectorcraft_cut::wait_at_byte(&program) {
        out["waitAtByte"] = json!(at);
    }
    match path {
        Some(path) => {
            // The path may have come to lead to that file since, and the cutter's language is known now.
            check_kept(s, path, p, &plan)?;
            super::fileio::write_file_with(path, &mut |w| w.write_all(&bytes))?;
            out["path"] = json!(path);
        }
        None => out["dataBase64"] = json!(vectorcraft_format::base64_encode(&bytes)),
    }
    Ok(out)
}

/// Refuses to write the program of `plan` to `path` when that would replace a file of the document
/// that `cut.export` with the params `p` may not replace ([`super::fileio::lossy_source`]).
fn check_kept(s: &Session, path: &str, p: &Value, plan: &Plan) -> Result<()> {
    let Some(source) = super::fileio::lossy_source(s.doc()?, p) else { return Ok(()) };
    super::fileio::check_files_not_lossy_overwrite(&source.writing(Some(plan.language.id())), [path], "cut.export")
}

/// The extension of the file that a `cut.export` of `doc` with the params `p` writes: its machine's
/// own, else that of the language it writes, which the document's registration marks can pick
/// ([`marked_language`]). Params the export refuses count as the default ones.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn file_extension(doc: &Document, p: &Value) -> &'static str {
    const C: &str = "cut.export";
    let options = options(p, C).unwrap_or_default();
    if let Some(own) = options.machine.and_then(|m| m.file_extension) {
        return own;
    }
    let page = marks_layer(doc, C).and_then(|marks| print_and_cut(doc, marks, C)).ok().flatten();
    let marked = page.and_then(|page| marked_language(p, &options, page.marks.system(), C).ok());
    marked.unwrap_or(options.language).extension()
}

/// The program `cut.export` writes for `p` (the keys of cut.preview), and its plan with the
/// encoding's warnings added: what the Cut dialog's Send sends. Not a command, so automation can
/// preview and export a cut job but not send one to a machine. [`check_send`] checks a file that the
/// job goes to.
pub fn program(s: &Session, p: &Value) -> Result<(Plan, Program)> {
    const C: &str = "cut.export";
    let (mut plan, _) = planned(s, p, C)?;
    let (program, warnings) = vectorcraft_cut::program(&plan).map_err(|e| bad(C, e.to_string()))?;
    add_warnings(&mut plan, warnings);
    Ok((plan, program))
}

/// Refuses to send a job to `file` when that is a file the document was read from and reading it left
/// things out, or a link to the document's own file, which is in another format. `source` is the
/// document's [`super::fileio::lossy_source`] for a write in the job's language. Finds `file` and the
/// document's files, which can wait for a folder that does not answer, so a sender runs it within its
/// time limit.
pub fn check_send(source: &super::fileio::LossySource, file: &str) -> Result<()> {
    if let Some(losses) = source.losses(file) {
        return Err(send_loses(losses));
    }
    source.check_drawing(file).map_err(|refusal| bad("cut.export", refusal))
}

/// The part of [`check_send`] that looks at no file, for the thread of the interface: refuses `file`
/// when it is spelled as a file the document was read from and reading it left things out.
pub fn check_send_name(source: &super::fileio::LossySource, file: &str) -> Result<()> {
    source.named_losses(file).map_or(Ok(()), |losses| Err(send_loses(losses)))
}

/// The refusal to send a job to a file the document was read from, when reading it left out `losses`.
fn send_loses(losses: &[String]) -> crate::EngineError {
    const C: &str = "cut.export";
    match super::fileio::listed_losses(losses) {
        (what, 0) => bad(
            C,
            format!(
                "this is the file the document was read from, and reading it left things out ({what}): sending the job there would lose them for good. Choose another file"
            ),
        ),
        (what, n) => bad(
            C,
            format!(
                "this is the file the document was read from, and reading it left things out ({what}; {n} more): sending the job there would lose them for good. Choose another file"
            ),
        ),
    }
}

/// Adds the encoding's warnings that the plan does not already have.
fn add_warnings(plan: &mut Plan, warnings: Vec<String>) {
    for warning in warnings {
        if !plan.warnings.contains(&warning) {
            plan.warnings.push(warning);
        }
    }
}

/// The cut plan `p` asks for, of the objects it names or the selection, and the speed of its time
/// estimate. Every value `p` gives is checked: a malformed or out-of-range one is an error.
fn planned(s: &Session, p: &Value, cmd: &str) -> Result<(Plan, f64)> {
    let mut options = options(p, cmd)?;
    let speed = number_or(p, "speed", DEFAULT_SPEED, cmd)?;
    if !SPEED.contains(&speed) {
        return Err(bad(cmd, "`speed` must be from 1 to 10000 mm per second"));
    }
    // Explicit ids can name a drawable child of a live object the collector cannot descend into.
    // The collector deduplicates paths reached through a container as well as directly.
    let mut ids = if given(p, "ids").is_some() { checked_ids_param(s, p, "ids", cmd)? } else { selected_roots(s)? };
    let doc = &s.doc()?.doc;
    // The registration marks are printed, never cut: nothing on the marks layer is. Another layer
    // with the same name is ordinary art.
    let marks = marks_layer(doc, cmd)?;
    let on_marks_layer = |id: NodeId| marks.is_some() && doc.layer_of(id) == marks;
    let mut seen = HashSet::new();
    ids.retain(|&id| seen.insert(id) && !on_marks_layer(id));
    if ids.is_empty() {
        return Err(bad(cmd, "nothing to cut: select paths or give `ids`"));
    }
    options.print_and_cut = print_and_cut(doc, marks, cmd)?;
    if let Some(page) = options.print_and_cut {
        options.language = marked_language(p, &options, page.marks.system(), cmd)?;
    }
    // An object inside a hidden group or layer is hidden too.
    let nodes: Vec<&Node> = ids.iter().filter(|&&id| doc.is_visible(id)).filter_map(|&id| doc.node(id)).collect();
    let mut plan = vectorcraft_cut::plan(&nodes, &options).map_err(|e| bad(cmd, e.to_string()))?;
    for node in &nodes {
        // Ancestry includes the layers and the object itself, which collect already checks.
        for id in doc.ancestry(node.id).into_iter().flatten().filter(|&id| id != node.id) {
            if let Some(container) = doc.node(id) {
                for warning in vectorcraft_cut::ignored_appearance(container) {
                    if !plan.warnings.iter().any(|w| w == warning) {
                        plan.warnings.push(warning.to_string());
                    }
                }
            }
        }
    }
    Ok((plan, speed))
}

/// The language a job with registration marks of `system` is cut in: the one `p` names, else the
/// machine's first language that searches for the marks, else the system's own
/// ([`MarkSystem::default_language`]: the Silhouette dialect of the CAMEO 4 for the Silhouette
/// marks, the CAMM-GL III of the GX-24 or of the GX-300 to GX-640 for the Roland circles). An error
/// when `p` names a language that does not search for these marks.
fn marked_language(p: &Value, options: &Options, system: MarkSystem, cmd: &str) -> Result<Language> {
    let searches = |l: &Language| system.searched_in(*l);
    if text_param(p, "language", cmd)?.is_some() {
        if !searches(&options.language) {
            return Err(bad(
                cmd,
                format!("{} registration marks need {}: {} does not search for them", system.id(), system.needs(), options.language.id()),
            ));
        }
        return Ok(options.language);
    }
    let machine_first = options.machine.and_then(|m| m.languages.iter().copied().find(searches));
    Ok(machine_first.unwrap_or(system.default_language()))
}

/// The cut options `p` gives, its omitted values at their defaults.
fn options(p: &Value, cmd: &str) -> Result<Options> {
    let d = Options::default();
    let l = Layout::default();
    let machine = match text_param(p, "machine", cmd)? {
        None => None,
        Some(id) => Some(vectorcraft_cut::machine(id).ok_or_else(|| bad(cmd, format!("`machine` must be a cut.machines id, not {id:?}")))?),
    };
    let language = match text_param(p, "language", cmd)? {
        None => machine.map_or(d.language, Machine::default_language),
        Some(id) => Language::from_id(id).ok_or_else(|| {
            let ids: Vec<&str> = Language::ALL.iter().map(|l| l.id()).collect();
            bad(cmd, format!("`language` must be one of {}, not {id:?}", ids.join(", ")))
        })?,
    };
    let tool = match text_param(p, "tool", cmd)? {
        None => machine.map_or(d.tooling.tool, Machine::default_tool),
        Some(id) => Tool::from_id(id).ok_or_else(|| {
            let ids: Vec<&str> = Tool::ALL.iter().map(|t| t.id()).collect();
            bad(cmd, format!("`tool` must be one of {}, not {id:?}", ids.join(", ")))
        })?,
    };
    let origin = match text_param(p, "origin", cmd)? {
        None => l.origin,
        Some(id) => Origin::from_id(id).ok_or_else(|| bad(cmd, format!("`origin` must be \"corner\" or \"center\", not {id:?}")))?,
    };
    let position = match p.get("position") {
        None | Some(Value::Null) => l.position_mm,
        Some(v) => finite_numbers::<2>(v).map(|[x, y]| (x, y)).ok_or_else(|| bad(cmd, "`position` must be [x, y] in mm"))?,
    };
    let whole = |key: &str, default: u32| -> Result<u32> { Ok(index_opt(p, key, cmd)?.map_or(default, |n| u32::try_from(n).unwrap_or(u32::MAX))) };
    let small = |key: &str| -> Result<Option<u8>> { Ok(index_opt(p, key, cmd)?.map(|n| u8::try_from(n).unwrap_or(u8::MAX))) };
    let steps = |key: &str| -> Result<Option<u32>> { Ok(index_opt(p, key, cmd)?.map(|n| u32::try_from(n).unwrap_or(u32::MAX))) };
    let optional = |key: &str| -> Result<Option<f64>> {
        match p.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(_) => number_or(p, key, 0.0, cmd).map(Some),
        }
    };
    let options = Options {
        tolerance_mm: number_or(p, "tolerance", d.tolerance_mm, cmd)?,
        layout: Layout {
            origin,
            position_mm: position,
            scale: number_or(p, "scale", l.scale, cmd)?,
            rotation_deg: number_or(p, "rotation", l.rotation_deg, cmd)?,
            mirror_horizontal: switch_or(p, "mirrorHorizontal", l.mirror_horizontal, cmd)?,
            mirror_vertical: switch_or(p, "mirrorVertical", l.mirror_vertical, cmd)?,
            copies: whole("copies", l.copies)?,
            columns: match index_opt(p, "columns", cmd)? {
                // The layout reads 0 as every copy in one row, so a given 0 is refused here.
                Some(0) => return Err(bad(cmd, "columns must be from 1 to 1,000")),
                _ => whole("columns", l.columns)?,
            },
            spacing_mm: number_or(p, "spacing", l.spacing_mm, cmd)?,
        },
        passes: small("passes")?.unwrap_or(d.passes),
        overcut_mm: number_or(p, "overcut", d.overcut_mm, cmd)?,
        limits: Limits {
            media_width_mm: optional("mediaWidth")?,
            media_length_mm: optional("mediaLength")?,
            cut_width_mm: None,
            max_passes: small("maxPasses")?,
            max_overcut_mm: optional("maxOvercut")?,
        },
        language,
        tooling: Tooling {
            tool,
            speed: steps("toolSpeed")?,
            force: steps("toolForce")?,
            acceleration: steps("toolAcceleration")?,
            condition: small("toolCondition")?,
            blade_offset_mm: optional("bladeOffset")?,
            depth: small("toolDepth")?,
        },
        machine,
        // `planned` reads the document's registration marks.
        print_and_cut: None,
    };
    Ok(options)
}

/// `v` to a ten-thousandth, for replies that stay readable.
fn round(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}
