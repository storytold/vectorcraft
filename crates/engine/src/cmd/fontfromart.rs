//! Turns art on the canvas into characters of the font a drawing makes: `document.addSelectionAsCharacters`.
//!
//! Each object or group is one character. The objects are read in rows, top to bottom, and left to right in a row
//! ([`reading_order`]). Every character gets a glyph artboard of one shared height, the art of a row stands on one
//! baseline, and all of it takes one scale, so the characters keep their sizes relative to each other.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use unicode_normalization::char::{canonical_combining_class, decompose_canonical};
use vectorcraft_doc::{ARTBOARD_GAP, Document, Node, NodeId, NodeKind, Scaling, SymbolBoxes};

use super::object::{choice, transform_node};
use super::{CommandSpec, bad, checked_ids_param, cmd, edit, given, has_doc, newdoc, number_or, switch_or, text_param};
use crate::font_design::GLYPH_LIMIT_ERROR;
use crate::font_export::{
    GLYPH_ADVANCE_RANGE, KEY, MAX_ADDED_GLYPH_ARTBOARDS, MAX_MAPPED_GLYPHS, default_baseline, default_margin, drawn_type_bounds, glyph_artboard_room,
    glyph_artboards, glyph_artwork_bounds, glyph_source, new_glyph_artboard, paints_letters_inside, require_saved_artboard_name_mapping,
    rounded_advance, supported_glyph,
};
use crate::{EngineError, Result, Session};

pub const ADD: &str = "document.addSelectionAsCharacters";
const ORDER: &str = "document.selectionCharacterOrder";

/// The scales `document.addSelectionAsCharacters` takes, percent.
pub const SCALES: std::ops::RangeInclusive<f64> = 1.0..=10_000.0;

/// How much of the room above and below the baseline the art takes on the artboards of a font's first characters.
const HEADROOM: f64 = 0.875;

/// The room, as a part of the size, that keeps rounding from putting art that fills an artboard past its edge.
const ROUNDING: f64 = 1e-9;

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "document.selectionCharacterOrder",
            "Order of Selected Characters",
            [],
            None,
            "{ids?} lists the objects document.addSelectionAsCharacters would make into characters, in reading order: rows from top to bottom, and from left to right in a row. Without ids it reads the selected objects. A group is one character, and an object listed with a group that holds it is part of that character. It refuses the same objects as that command and leaves the document as it was → {objects: [{id, name, row, bounds: [x, y, width, height]}]}",
            has_doc,
            order_command
        ),
        cmd!(
            "document.addSelectionAsCharacters",
            "Add Selection as Characters",
            [],
            None,
            "{characters, ids?, art?: move|copy, scale?: percent, baseline?, margin?, autoSpace?} makes each selected object or group a character of the font, in one undo step. characters has one character for each object, in the order document.selectionCharacterOrder lists them; with ids the characters go to those objects in the order given. Whitespace between the characters is skipped. Each character gets an artboard named by its U+ code, with the margin on both sides, and the artboards go clear of the other artboards and art. The art of a row stands on one baseline: the middle one of the bottoms of its digits and its Latin, Greek and Cyrillic letters without a descender or a mark below, or of all its art when it has none of those. Hidden objects and guides in a group do not count, and type is measured by its painted letters, also those that only the fill or stroke of a group or layer around it paints. All art takes one scale, strokes and effects included. In a drawing without characters the artboards get a height that fits the art, or the width of the widest object when no object has a height; otherwise they have the height of the artboard of the first mapped character, and art that does not fit is made smaller when scale is omitted. scale is from 1 to 10,000. baseline is 0 to 1,000 units from the top of an artboard, margin is 0 to 500 units, and autoSpace is the spacing issues are checked with; when omitted, they are the saved font settings, or 800, 50 and false. Align to Pixel Grid is turned off for the placed art, so that it stays on the baseline, and the ends of smart connectors in it are unlinked from their shapes. move (the default) moves the art, copy leaves it and places copies. The placed art is selected. At most 1,000 objects at a time. When the characters can be added, typing in progress ends first, as an undo step of its own, and they are checked again: the typing stays when the finished text then makes the command report an error. An error, which adds no character and moves no art, when the counts differ, a character is given twice, is unsupported or already has an artboard, an object is locked, hidden, a guide, a layer or part of a clipping group, masked art, a template layer or a live object, the art at this scale does not fit, Global Edit is active, or the font uses a saved character sequence → {characters:[{character, index, id}], scale, issues: [{character, index, message, detail}], warning?}. issues lists what document.auditFontOutlines finds in the new characters with the saved font features, such as open paths, strokes without a fill and live type; warning says why all or a part of that check could not run.",
            has_doc,
            add_command
        ),
    ]
}

/// One object that becomes a character.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtItem {
    pub id: NodeId,
    /// The object's name in the Layers panel.
    pub name: String,
    pub bounds: Rect,
    /// The row it stands in, from 0 at the top.
    pub row: usize,
}

/// The characters of a text, without the whitespace between them.
pub fn typed_characters(text: &str) -> Vec<char> {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

/// The objects `ids` of the active document, or the selected ones, as characters in reading order. An object inside
/// another one of them belongs to that one's character, and a path of a compound path stands for the whole of it.
pub fn art_in_reading_order(session: &Session, ids: Option<&[NodeId]>) -> Result<Vec<ArtItem>> {
    let ids = match ids {
        Some(ids) => edit::roots_in_paint_order(&session.doc()?.doc, ids),
        None => edit::selected_roots(session)?,
    };
    characters_of(session, ids, ADD)
}

/// Checks `document.addSelectionAsCharacters` with `p` without changing the document and returns the scale it would
/// give the art, in percent.
pub fn check(session: &Session, p: &Value) -> Result<f64> {
    plan(session, p).map(|plan| plan.scale * 100.)
}

fn order_command(session: &mut Session, p: &Value) -> Result<Value> {
    let objects: Vec<Value> = art(session, p, ORDER)?
        .into_iter()
        .map(|item| {
            let b = item.bounds;
            json!({"id": item.id.0, "name": item.name, "row": item.row, "bounds": [b.x0, b.y0, b.width(), b.height()]})
        })
        .collect();
    Ok(json!({ "objects": objects }))
}

fn add_command(session: &mut Session, p: &Value) -> Result<Value> {
    let mut planned = plan(session, p)?;
    // A typing session ends here as `session.edit` would end it, so that the places avoid what was typed.
    if !session.previewing && edit::typing_in_progress(session) {
        edit::settle_interaction(session)?;
        planned = plan(session, p)?;
    }
    let Plan { placed, scale, copy, settings } = planned;
    let characters: BTreeSet<char> = placed.iter().map(|placed| placed.character).collect();
    // The strokes and effects of a character scale with its outline, whatever the preferences are.
    let scaling = Scaling { effects: Some(vectorcraft_render::effects::scale_effect), symbol_art_strokes: true, patterns: true, ..true.into() };
    let made = session.edit_with_mesh_transforms("Add Selection as Characters", |d, sel, record| {
        let roots: Vec<NodeId> = placed.iter().map(|placed| placed.id).collect();
        let targets = if copy { edit::duplicate_in(d, sel, &roots, Affine::IDENTITY)? } else { roots };
        let mut made = Vec::with_capacity(targets.len());
        let mut masks = vectorcraft_doc::TransformedMasks::default();
        for (id, placed) in targets.iter().zip(&placed) {
            if let Some(node) = d.node_mut(*id) {
                keep_as_drawn(node);
                transform_node(node, placed.transform, scaling, true, &mut masks);
                if !copy {
                    record(*id, placed.transform, scaling);
                }
            }
            let index = d.artboards.len();
            let board = new_glyph_artboard(d.next_artboard_id(), placed.character, placed.board);
            d.artboards.push(board);
            made.push(json!({"character": placed.character, "index": index, "id": id.0}));
        }
        sel.set(targets);
        Ok(made)
    })?;
    let mut result = json!({"characters": made, "scale": scale * 100., "issues": []});
    // With the saved font features, so that issues such as weight masters that don't match show.
    let audit = json!({"sequence": "", "baseline": settings.baseline, "autoSpace": settings.auto_space, "margin": settings.margin});
    match crate::font_audit::command(session, &audit) {
        Ok(audit) => {
            let new = |issue: &&Value| issue["character"].as_str().and_then(|ch| ch.parse::<char>().ok()).is_some_and(|ch| characters.contains(&ch));
            result["issues"] = audit["issues"].as_array().into_iter().flatten().filter(new).cloned().collect();
            // Errors of the saved font features themselves, which keep a part of the check from running.
            if let Some(error) = ["weightError", "componentError", "variationError"].iter().find_map(|key| audit[*key].as_str()) {
                result["warning"] = json!(error.replace('\n', " "));
            }
        }
        // The characters are in the drawing by now, so a check that can't run is a warning and no error.
        Err(EngineError::BadParams { msg, .. }) => result["warning"] = json!(msg),
        Err(error) => result["warning"] = json!(error.to_string()),
    }
    Ok(result)
}

/// The font settings that place glyphs.
struct FontSettings {
    baseline: u16,
    margin: u16,
    auto_space: bool,
}

impl FontSettings {
    /// The settings `p` gives, else the saved ones, else the defaults.
    fn read(doc: &Document, p: &Value) -> Result<Self> {
        let saved = |key| doc.unknown.get(KEY).and_then(|settings| settings.get(key)).filter(|value| !value.is_null());
        let units = |key, limit: u16, default: u16| match given(p, key).or_else(|| saved(key)) {
            None => Ok(default),
            Some(value) => value
                .as_u64()
                .and_then(|units| u16::try_from(units).ok())
                .filter(|units| *units <= limit)
                .ok_or_else(|| bad(ADD, format!("The font {key} must be a whole number from 0 to {limit}."))),
        };
        Ok(Self {
            baseline: units("baseline", 1000, default_baseline())?,
            margin: units("margin", 500, default_margin())?,
            auto_space: switch_or(p, "autoSpace", saved("autoSpace").and_then(Value::as_bool).unwrap_or_default(), ADD)?,
        })
    }
}

/// Turns Align to Pixel Grid off for `node` and the objects in it, and unlinks the ends of smart connectors. A glyph
/// stands on the baseline of its artboard: snapping to whole pixels would move it off, and an end linked to a shape
/// would go back to that shape.
fn keep_as_drawn(node: &mut Node) {
    if node.extras().pixel_aligned {
        node.extras_mut().pixel_aligned = false;
    }
    if node.extras().connector.is_some()
        && let Some(connector) = &mut node.extras_mut().connector
    {
        (connector.start, connector.end, connector.keep_copied_route) = (None, None, false);
    }
    for child in node.children_mut().into_iter().flatten() {
        keep_as_drawn(Arc::make_mut(child));
    }
}

/// An object, the artboard its character gets and the transform that takes the art there.
struct Placed {
    id: NodeId,
    character: char,
    board: Rect,
    transform: Affine,
}

struct Plan {
    placed: Vec<Placed>,
    /// 1 is the size of the art now.
    scale: f64,
    copy: bool,
    settings: FontSettings,
}

fn plan(session: &Session, p: &Value) -> Result<Plan> {
    let copy = choice(p, ADD, "art", &["move", "copy"])? == Some("copy");
    let requested = given(p, "scale").map(|_| number_or(p, "scale", 100., ADD)).transpose()?;
    if requested.is_some_and(|scale| !SCALES.contains(&scale)) {
        return Err(bad(ADD, "`scale` must be from 1 to 10,000 percent"));
    }
    let characters = typed_characters(text_param(p, "characters", ADD)?.ok_or_else(|| bad(ADD, "Enter a character for each object."))?);
    let mut items = art(session, p, ADD)?;
    if given(p, "ids").is_some() {
        // The characters go to the given objects in the order given.
        let ids = checked_ids_param(session, p, "ids", ADD)?;
        let places: HashMap<NodeId, usize> = ids.into_iter().enumerate().map(|(place, id)| (id, place)).collect();
        items.sort_by_key(|item| places.get(&item.id).copied());
    }
    let doc = &*session.doc()?.doc.without_edit_modes();
    require_saved_artboard_name_mapping(doc).map_err(|error| bad(ADD, error))?;
    let mapped = glyph_artboards(doc, "").map_err(|error| bad(ADD, error))?;
    check_characters(&characters, items.len(), &mapped)?;
    let settings = FontSettings::read(doc, p)?;
    let baseline = f64::from(settings.baseline) / 1000.;
    let baselines = row_baselines(&items, &characters);
    // How far the art reaches above and below the baseline of its row.
    let (mut above, mut below) = (0_f64, 0_f64);
    for item in &items {
        let base = baselines[item.row];
        (above, below) = (above.max(base - item.bounds.y0), below.max(item.bounds.y1 - base));
    }
    // Art belongs to the artboard its center is on, and the bottom edge is not on it: a level line can't lie there.
    let level = || items.iter().any(|item| item.bounds.center().y >= baselines[item.row]);
    if (above > 0. && settings.baseline == 0) || (settings.baseline == 1000 && (below > 0. || level())) {
        return Err(bad(ADD, "The font's baseline leaves no room for this art. Move the baseline between 0 and 1,000 units."));
    }
    let source = glyph_source(doc, &mapped);
    let ratio = |size: f64, share: f64| if size > 0. { size / share } else { 0. };
    let (height, scale) = if mapped.is_empty() {
        let scale = requested.map_or(1., |percent| percent / 100.);
        let size = ratio(above, baseline).max(ratio(below, 1. - baseline)) / HEADROOM;
        // Level lines alone, such as a dash, have no height: the artboards get the width of the widest one as theirs.
        let size = if size > 0. { size } else { items.iter().map(|item| item.bounds.width()).fold(0., f64::max) };
        (size * scale, scale)
    } else {
        let fits = 1. / (ratio(above, baseline).max(ratio(below, 1. - baseline)) / source.height());
        // Rounding must not refuse art that fills the artboard, such as characters added at the largest scale before.
        if let Some(percent) = requested.filter(|percent| percent / 100. > fits * (1. + ROUNDING)) {
            let largest = (fits * 1000.).floor() / 10.;
            let message = format!("At {percent}% the art is taller than the glyph artboards. The largest scale that fits is {largest}%.");
            return Err(bad(ADD, message));
        }
        (source.height(), requested.map_or(1., |percent| percent / 100.).min(fits * (1. - ROUNDING)))
    };
    let margin = (f64::from(settings.margin) / 1000.).max(ROUNDING) * height;
    let widths: Vec<f64> = items.iter().map(|item| item.bounds.width() * scale + 2. * margin).collect();
    if !newdoc::side_in_range(height) || !widths.iter().all(|width| newdoc::side_in_range(*width)) {
        return Err(newdoc::side_error(ADD, doc.units));
    }
    if let Some((_, ch)) = widths.iter().zip(&characters).find(|(width, _)| !GLYPH_ADVANCE_RANGE.contains(&rounded_advance(**width, height))) {
        return Err(bad(ADD, format!("The art for {ch} is too wide or too narrow for its height. A character is from 1 to 16,000 units wide.")));
    }
    let boards = board_grid(&widths, height);
    let block = boards.iter().copied().reduce(|a, b| a.union(b)).unwrap_or_default();
    let room = glyph_artboard_room(doc, block + source.origin().to_vec2(), &glyph_artwork_bounds(doc))?;
    let placed = items
        .iter()
        .zip(&characters)
        .zip(boards)
        .map(|((item, &character), board)| {
            let board = board + room.origin().to_vec2();
            let from = Point::new(item.bounds.x0, baselines[item.row]);
            let to = Point::new(board.x0 + margin, board.y0 + baseline * height);
            let transform = Affine::translate(to.to_vec2()) * Affine::scale(scale) * Affine::translate(-from.to_vec2());
            Placed { id: item.id, character, board, transform }
        })
        .collect();
    Ok(Plan { placed, scale, copy, settings })
}

/// Refuses characters that can't each go to one of `objects` objects.
fn check_characters(characters: &[char], objects: usize, mapped: &[(char, usize)]) -> Result<()> {
    if characters.len() != objects {
        return Err(bad(
            ADD,
            format!(
                "Enter one character for each object. Objects: {objects}, characters: {}. Group the parts of one character first.",
                characters.len()
            ),
        ));
    }
    let mut seen = BTreeSet::new();
    for &ch in characters {
        if !supported_glyph(ch) {
            return Err(bad(ADD, format!("A font can't hold this character: U+{:04X}.", u32::from(ch))));
        }
        if !seen.insert(ch) {
            return Err(bad(ADD, format!("Enter each character once. {ch} is there twice.")));
        }
        if mapped.binary_search_by_key(&ch, |(character, _)| *character).is_ok() {
            return Err(bad(ADD, format!("An artboard already maps to {ch}.")));
        }
    }
    if mapped.len() + characters.len() > MAX_MAPPED_GLYPHS { Err(bad(ADD, GLYPH_LIMIT_ERROR)) } else { Ok(()) }
}

/// The objects `p` gives as `ids`, else the selected ones, in reading order. Every one can become a character.
/// [`ORDER`] reads `ids` as it reads those objects selected: one inside another one belongs to that one's
/// character. [`ADD`] gives each of them the character at its place in the list, so it refuses such a list.
fn art(session: &Session, p: &Value, cmd: &str) -> Result<Vec<ArtItem>> {
    if given(p, "ids").is_none() {
        return characters_of(session, edit::selected_roots(session)?, cmd);
    }
    let ids = checked_ids_param(session, p, "ids", cmd)?;
    let listed = ids.len();
    let ids = edit::outermost_once(&session.doc()?.doc, ids);
    if cmd == ADD && ids.len() != listed {
        return Err(bad(cmd, "List each object once, and no object inside another one."));
    }
    characters_of(session, ids, cmd)
}

/// The objects `ids`, none inside another one, in reading order. Every one can become a character.
fn characters_of(session: &Session, ids: Vec<NodeId>, cmd: &str) -> Result<Vec<ArtItem>> {
    let state = session.doc()?;
    let doc = &state.doc;
    if ids.is_empty() {
        return Err(bad(cmd, "Select the art to add."));
    }
    if state.global_edit.is_some() {
        // It would move the similar objects as well.
        return Err(bad(cmd, "Stop Global Edit first."));
    }
    if ids.len() > MAX_ADDED_GLYPH_ARTBOARDS {
        return Err(bad(cmd, "Add at most 1,000 characters at a time."));
    }
    if doc.mask_edit.is_some() || doc.symbol_edit.is_some() || doc.pattern_edit.is_some() {
        return Err(bad(cmd, "Leave the symbol, pattern or opacity mask you are editing first."));
    }
    let editable = doc.editable();
    let symbols = doc.symbol_boxes();
    let mut items = Vec::with_capacity(ids.len());
    for id in ids {
        let node = doc.node(id).filter(|node| !node.is_layer()).ok_or_else(|| bad(cmd, "A layer can't be a character. Select the art in it."))?;
        let refuse = |why: &str| bad(cmd, format!("{} {why}", node.display_name()));
        if node.is_guide() {
            return Err(refuse("is a guide and can't be a character."));
        }
        if !editable(id) {
            return Err(refuse("is locked or hidden. Unlock and show it first."));
        }
        let up = doc.ancestry(id).unwrap_or_default();
        let parents: Vec<&Node> = up.iter().filter(|up| **up != id).filter_map(|up| doc.node(*up)).collect();
        if !parents.iter().all(|parent| holds_loose_art(parent)) {
            return Err(refuse("is part of a clipping group, masked art, a template layer or a live object. Release that first."));
        }
        let group_paint = parents.iter().any(|parent| paints_letters_inside(&parent.appearance));
        let bounds = drawn_box(node, &symbols, group_paint)
            .filter(|bounds| bounds.is_finite() && bounds.width().max(bounds.height()) > 0.)
            .ok_or_else(|| refuse("has no size."))?;
        items.push(ArtItem { id, name: node.display_name(), bounds, row: 0 });
    }
    Ok(reading_order(items))
}

/// Whether art in `parent` can move to another place and still show: `parent` is a layer or a group that does not clip
/// or mask what is in it, does not draw it anew as a graph, an Image Trace object and a Shaper group do, and does not
/// keep a place for it as an Objects on Path group does.
fn holds_loose_art(parent: &Node) -> bool {
    let extras = parent.extras();
    matches!(parent.kind, NodeKind::Layer { .. } | NodeKind::Group { .. })
        && !parent.clips()
        && !parent.is_compound_shape()
        && !parent.is_template()
        && extras.mask.as_ref().is_none_or(|mask| mask.disabled)
        && extras.graph.is_none()
        && extras.trace.is_none()
        && extras.shaper.is_none()
        && extras.objects_on_path.is_none()
}

/// The box of what `node` draws, without its strokes. As in font export, hidden objects and guides in a group do not
/// count. Type is measured by its letters, so that it stands on the baseline once it is converted to paths.
/// Its letters without paint count as well when a group or layer around it paints them, as one around `node` does with
/// `group_paint`.
fn drawn_box(node: &Node, symbols: &SymbolBoxes, group_paint: bool) -> Option<Rect> {
    match &node.kind {
        NodeKind::Group { clip: false, .. } => {
            let group_paint = group_paint || paints_letters_inside(&node.appearance);
            node.drawn_children()
                .filter(|child| child.opacity > 0. && !child.is_guide())
                .fold(None, |all, child| craft_geom::union_opt(all, drawn_box(child, symbols, group_paint)))
        }
        NodeKind::Text(text) => drawn_type_bounds(node, text, group_paint),
        _ => node.geometric_bounds_with(symbols),
    }
}

/// A row of characters: the top and bottom of its tallest object, and the objects.
struct ArtRow {
    top: f64,
    bottom: f64,
    items: Vec<ArtItem>,
}

impl ArtRow {
    fn center(&self) -> f64 {
        f64::midpoint(self.top, self.bottom)
    }

    /// Whether `item` is centered in the row, `slack` above and below included.
    fn centers(&self, item: &ArtItem, slack: f64) -> bool {
        let center = item.bounds.center().y;
        center >= self.top - slack && center <= self.bottom + slack
    }

    /// Whether half of `item` or more is level with the row.
    fn covers_half(&self, item: &ArtItem) -> bool {
        let covered = item.bounds.y1.min(self.bottom) - item.bounds.y0.max(self.top);
        covered > 0. && covered >= item.bounds.height() / 2.
    }

    /// Whether `other`, a row of shorter objects, holds marks beside this row's letters, such as an underscore: they are centered
    /// close above or below the row, and none is over or under a letter as in a row of its own.
    fn takes_marks(&self, other: &ArtRow) -> bool {
        let slack = (self.bottom - self.top) / 4.;
        let beside = |mark: &ArtItem| self.items.iter().all(|item| item.bounds.x1.min(mark.bounds.x1) <= item.bounds.x0.max(mark.bounds.x0));
        other.items.iter().all(|mark| self.centers(mark, slack)) && other.items.iter().all(beside)
    }
}

/// `items` in rows from top to bottom and from left to right in a row, each with its row.
///
/// The tallest object of a row starts it, and an object joins the row it is centered in or that covers half of it, the
/// nearest one of several. Marks beside the letters of a taller row, up to a quarter of its height above or below it,
/// join it afterwards ([`ArtRow::takes_marks`]).
fn reading_order(mut items: Vec<ArtItem>) -> Vec<ArtItem> {
    items.sort_by(|a, b| b.bounds.height().total_cmp(&a.bounds.height()));
    let mut found: Vec<ArtRow> = Vec::new();
    for item in items {
        let distance = |row: &ArtRow| (row.center() - item.bounds.center().y).abs();
        let level = |row: &ArtRow| row.centers(&item, 0.) || row.covers_half(&item);
        let row = found.iter_mut().filter(|row| level(row)).min_by(|a, b| distance(a).total_cmp(&distance(b)));
        match row {
            Some(row) => row.items.push(item),
            None => found.push(ArtRow { top: item.bounds.y0, bottom: item.bounds.y1, items: vec![item] }),
        }
    }
    // Taller rows come first.
    let mut rows: Vec<ArtRow> = Vec::new();
    for row in found {
        let distance = |taller: &ArtRow| (taller.center() - row.center()).abs();
        match rows.iter_mut().filter(|taller| taller.takes_marks(&row)).min_by(|a, b| distance(a).total_cmp(&distance(b))) {
            Some(taller) => taller.items.extend(row.items),
            None => rows.push(row),
        }
    }
    rows.sort_by(|a, b| a.top.total_cmp(&b.top));
    let mut ordered = Vec::new();
    for (index, row) in rows.into_iter().enumerate() {
        let mut items = row.items;
        items.sort_by(|a, b| a.bounds.x0.total_cmp(&b.bounds.x0).then(a.bounds.y0.total_cmp(&b.bounds.y0)).then(a.id.cmp(&b.id)));
        ordered.extend(items.into_iter().map(|item| ArtItem { row: index, ..item }));
    }
    ordered
}

/// Whether `ch` is a digit, a Latin, Greek or Cyrillic letter or punctuation that stands on the baseline in most
/// typefaces, without a part or a mark below it.
fn stands_on_baseline(ch: char) -> bool {
    let (mut letter, mut marked_below) = (ch, false);
    decompose_canonical(ch, |part| match canonical_combining_class(part) {
        0 => letter = part,
        // A cedilla, an ogonek or another mark below the letter.
        202 | 220 => marked_below = true,
        _ => {}
    });
    if marked_below {
        return false;
    }
    match letter {
        'Q' | 'J' | 'g' | 'j' | 'p' | 'q' | 'y' | 'þ' | 'ŋ' | 'ĳ' | 'Ĳ' | 'ƒ' => false,
        'β' | 'γ' | 'ζ' | 'η' | 'μ' | 'ξ' | 'ρ' | 'ς' | 'φ' | 'χ' | 'ψ' => false,
        'Д' | 'Ц' | 'Щ' | 'Џ' | 'д' | 'р' | 'у' | 'ф' | 'ц' | 'щ' | 'ђ' | 'ј' | 'џ' => false,
        '.' | '!' | '?' | ':' => true,
        // The Latin supplements, Greek and Cyrillic.
        '\u{C0}'..='\u{17F}' | '\u{391}'..='\u{3C9}' | '\u{400}'..='\u{45F}' => letter.is_alphabetic(),
        _ => letter.is_ascii_alphanumeric(),
    }
}

/// The baseline of each row of `items`, which `characters` go to: the middle one of the bottoms of the art that stands
/// on the baseline, or of all the row's art when none is known to. A round letter that reaches below the baseline does
/// not lower it that way.
fn row_baselines(items: &[ArtItem], characters: &[char]) -> Vec<f64> {
    let rows = items.iter().map(|item| item.row + 1).max().unwrap_or_default();
    let mut bottoms: Vec<(Vec<f64>, Vec<f64>)> = vec![Default::default(); rows];
    for (item, ch) in items.iter().zip(characters) {
        let (standing, all) = &mut bottoms[item.row];
        if stands_on_baseline(*ch) {
            standing.push(item.bounds.y1);
        }
        all.push(item.bounds.y1);
    }
    bottoms
        .into_iter()
        .map(|(standing, all)| {
            let mut row = if standing.is_empty() { all } else { standing };
            row.sort_by(f64::total_cmp);
            row.get(row.len().saturating_sub(1) / 2).copied().unwrap_or_default()
        })
        .collect()
}

/// Artboards of `widths` and one `height` in rows that together are about as wide as they are tall, from the origin.
fn board_grid(widths: &[f64], height: f64) -> Vec<Rect> {
    let line = widths.iter().map(|width| width + ARTBOARD_GAP).sum::<f64>();
    let rows = (line / (height + ARTBOARD_GAP)).sqrt().round().max(1.);
    let widest = line / rows;
    let (mut x, mut y) = (0., 0.);
    widths
        .iter()
        .map(|width| {
            // Half of an artboard may pass the width, so that the last row is no single one.
            if x > 0. && x + width / 2. > widest {
                (x, y) = (0., y + height + ARTBOARD_GAP);
            }
            let board = Rect::new(x, y, x + width, y + height);
            x += width + ARTBOARD_GAP;
            board
        })
        .collect()
}

#[cfg(test)]
mod tests;
