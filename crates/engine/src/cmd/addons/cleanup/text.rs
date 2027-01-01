//! Artwork Cleanup's text tools: Break Text into Lines / Paragraphs / Words / Glyphs, Combine Point
//! Text, Join Point Text, Split Text at Cursor, Remove Line / Paragraph Breaks, Set Alignment, Keep Position, Reset
//! Text Transform and Replace Missing Fonts. Each is one undo step. Pieces keep their characters'
//! styles and stay where the layout drew them: each is moved so the glyph of its first character
//! lands where it was.

#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, HashMap};

use craft_geom::{Affine, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_brush::stored_art::StoredArt;
use vectorcraft_doc::random_transform::settle_appearance;
use vectorcraft_doc::text::TypeStyles;
use vectorcraft_doc::{
    Appearance, CharClass, CharStyle, CompositeFont, CompositePart, Document, Justify, Node, NodeId, NodeKind, ParaStyle, Shared, TextKind,
    TextObject, TextRun,
};
use vectorcraft_text::{FontDb, FontMatch, FontName, edit};

use crate::cmd::compositefonts;
use crate::cmd::fonts::{art_texts_of, edit_art_texts_of, family_to_set, font_unavailable, warn_set_fonts};
use crate::cmd::textedit::{editing_range, editing_story};
use crate::cmd::typecmd::{realign_in_place, refresh_bounds, with_contour_scale_warning};
use crate::cmd::{CommandSpec, bad, checked_ids_or_selection, cmd, has_doc, has_selection, switch_or, text_param};
use crate::{EngineError, Result, Session};

use vectorcraft_addons::cleanup::text::{
    By, Piece, Source, break_cuts, glyph_starting, layout, merge, snap_paints, story_cuts, text_of, texts_under,
};

/// Most pieces Break Text and Split Text at Cursor make at once.
const MAX_PIECES: usize = 20_000;
/// Most breaks Remove Line / Paragraph Breaks removes at once.
const MAX_BREAKS: usize = 200_000;
/// Most pieces Combine Point Text tries to join, counted over every try: past it, what it joined
/// so far is the result.
const MAX_JOIN_TRIES: usize = 200_000;
/// Combine Point Text: pieces whose baselines are within this many ems of each other share a line
/// (the difference becomes baseline shift); a gap wider than `MAX_GAP` ems, or an overlap of more
/// than `MAX_OVERLAP`, starts another object.
const SAME_LINE: f64 = 0.4;
const MAX_GAP: f64 = 10.0;
const MAX_OVERLAP: f64 = 1.0;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "addon.cleanup.breakText",
            "Break Text",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{by?: \"lines\"|\"paragraphs\"|\"words\"|\"glyphs\" (lines), ids?: [id…] (default: the selection; the type they name is taken locked or hidden too)} each horizontal point or area type object becomes point type objects, one per line, paragraph, word or glyph, each where its characters were and with their character styles (pattern tiles and placed gradients stay where they were), as one undo step; spaces between pieces go, a paragraph's lines stay lines (a wrapped line ends in a line break), justified lines close up, and a paragraph broken out whole keeps its bullet (not its number; other pieces have no list markers). Type on a path, vertical type, threaded type and area type whose text doesn't fit stay as they are → {ids (the pieces, selected), skipped}",
            has_selection,
            break_text
        ),
        cmd!(
            "addon.cleanup.combineText",
            "Combine Point Text",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{ids?: [id…] (default: the selection; the type they name is taken locked or hidden too)} merge one-line horizontal point type into as few objects as it can, every glyph staying where it was: pieces turned and sheared alike, as visible and as locked (their groups and layers included), whose baselines line up (within 0.4 em; the difference becomes baseline shift) join left to right, a space goes between pieces at least half a space apart, and tracking on the character before each piece keeps the spacing; each object keeps its character styles, their pattern tiles and placed gradients staying where they were, and the leftmost piece of each run its place and paint, as one undo step → {ids (the objects made, selected), combined (pieces merged into them), warning?, skipped?: [{id, reason}] (character contour scale refusals)}",
            has_selection,
            combine_text
        ),
        cmd!(
            "addon.cleanup.joinText",
            "Join Point Text",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{ids?: [id…] (default: the selection; the type they name is taken locked or hidden too)} join one-line horizontal point type into one point type object, as one undo step: pieces turned and sheared like the top-left one, and as visible and as locked (their groups and layers included), are read as lines (baselines within 0.4 em of each other), top to bottom, each line's pieces left to right with a space between them; each line becomes a paragraph, left aligned, and keeps the distance between baselines as its leading. The text keeps its character styles, and the pattern tiles and placed gradients of each piece move with its characters; the object takes the top-left piece's place and paint, and the other pieces go → {id (selected), joined (pieces merged into it), lines, warning?, skipped?: [{id, reason}] (character contour scale refusals)}",
            has_selection,
            join_text
        ),
        cmd!(
            "addon.cleanup.removeBreaks",
            "Remove Breaks",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{kind: \"line\"|\"paragraph\", ids?: [id…] (the type they name is taken locked or hidden too)} remove the forced line breaks (line) or paragraph returns (paragraph) in the characters selected with a Type tool (after Select All in a frame of threaded text, in the text of every frame of the story, locked and hidden frames included), else in all the text of the selected type, as one undo step; a break between two words becomes a space, the frames of a threaded story selected all together being read as one text → {ids, removed}",
            has_selection,
            remove_breaks
        ),
        cmd!(
            "addon.cleanup.splitText",
            "Split Text at Cursor",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{} while a Type tool edits horizontal point or area type: the text before the selected characters, they and the text after become point type objects of their own (at a cursor: before and after it), each where its characters and their pattern tiles and placed gradients were, as one undo step; spaces at the ends of each piece go, and editing ends with the pieces selected → {ids}",
            editing_text,
            split_text
        ),
        cmd!(
            "addon.cleanup.alignInPlace",
            "Set Alignment, Keep Position",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{align: \"left\"|\"center\"|\"right\", ids?: [id…] (default: the selection; the type they name is taken locked or hidden too)} align every paragraph of each horizontal point type object so, moving the object so its longest line stays where it is (one line: the text doesn't move), as one undo step → {ids (the objects changed)}",
            has_selection,
            align_in_place
        ),
        cmd!(
            "addon.cleanup.resetTextTransform",
            "Reset Text Transform",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{scale?: bool (false: the horizontal scale stays; true: it goes too, the object's and every character's), ids?: [id…] (default: the selection; the type they name is taken locked or hidden too)} take the rotation, shear and reflection off each point type object, its size and the centre of its text staying, as one undo step → {ids (the objects changed)}",
            has_selection,
            reset_transform
        ),
        cmd!(
            "addon.cleanup.replaceFonts",
            "Replace Missing Fonts…",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{font?: family (default: Source Sans 3; any family name or alias)} replace unavailable fonts and retained PostScript names that differ from the displayed face throughout the document, including hidden and locked type, masks, symbols, patterns, brushes and graph designs, as one undo step. Type that a font embedded in the file draws keeps its PostScript name when its family is available. Use the closest style of an ordinary replacement, also in unavailable parts of composite fonts whose missing family draws type. A composite replacement sets the type in that font. Fails if no fonts are missing, if the only missing fonts in use are parts of the replacement composite font, if a composite font hides the replacement's stored family, or if the replacement is unavailable (includes font folder problems) → {runs (style runs changed or drawn in a changed part), font, warning? (unavailable part fonts and styles), warningDetails? (warnings one by one)}",
            has_doc,
            replace_fonts
        ),
    ]
}

/// Enabled while a Type tool edits text.
fn editing_text(s: &Session) -> std::result::Result<(), String> {
    match s.tool_options().get("editing") {
        Some(v) if !v.is_null() => Ok(()),
        _ => Err("Click in type with a Type tool to split it".into()),
    }
}

/// The type objects a command acts on: those under the objects `ids` names, locked and hidden ones
/// included, else those under the selection that can be edited ([`texts_under`]).
fn target_texts(s: &Session, p: &Value, command: &str) -> Result<Vec<NodeId>> {
    let named = p.get("ids").is_some_and(|v| !v.is_null());
    texts_under(&s.doc()?.doc, &checked_ids_or_selection(s, p, command)?, named)
}

#[cfg(test)]
thread_local! {
    /// Tests: how many times [`thread_index`] went through the document's threads on this thread.
    static THREAD_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Each object the document's text threads list, with the index of the first thread that lists it.
fn thread_index(d: &Document) -> std::collections::HashMap<NodeId, usize> {
    #[cfg(test)]
    THREAD_SCANS.with(|c| c.set(c.get() + 1));
    let mut out = std::collections::HashMap::new();
    for (i, thread) in d.text_threads.iter().enumerate() {
        for id in thread {
            out.entry(*id).or_insert(i);
        }
    }
    out
}

/// Put each object of `items` (id, the node, its pieces) out of the document, its pieces in its
/// place, as one undo step labelled `label`, the pieces selected → their ids.
fn replace_with_pieces(s: &mut Session, label: &str, items: Vec<(NodeId, Node, Vec<TextObject>)>) -> Result<Vec<u64>> {
    s.edit(label, |d, sel| {
        let (mut made, mut places) = (vec![], vec![]);
        for (id, mut node, pieces) in items {
            // A light template: the pieces take its paint and attributes, not its text.
            node.kind = NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "", CharStyle::default())));
            let nodes: Vec<Node> = pieces
                .into_iter()
                .map(|mut t| {
                    refresh_bounds(&mut t);
                    let mut n = d.reid(&node);
                    n.kind = NodeKind::Text(Box::new(t));
                    n
                })
                .collect();
            made.extend(nodes.iter().map(|n| n.id));
            places.push((id, nodes));
        }
        d.insert_beside(places, true)?;
        // Pieces of locked or hidden type stay unselected.
        let editable = d.editable();
        sel.set(made.iter().copied().filter(|id| editable(*id)));
        Ok(made.iter().map(|i| i.0).collect())
    })
}

fn ids_json(ids: &[NodeId]) -> Vec<u64> {
    ids.iter().map(|i| i.0).collect()
}

fn break_text(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.breakText";
    let by = match text_param(p, "by", C)?.unwrap_or("lines") {
        "lines" => By::Lines,
        "paragraphs" => By::Paragraphs,
        "words" => By::Words,
        "glyphs" => By::Glyphs,
        other => return Err(bad(C, format!("`by` must be lines, paragraphs, words or glyphs, not {other:?}"))),
    };
    let d = &s.doc()?.doc;
    let (mut items, mut skipped, mut count) = (vec![], vec![], 0);
    let ids = target_texts(s, p, C)?;
    let threads = thread_index(d);
    for id in ids {
        let (Some(src), Some(node)) = (Source::of(d, id, threads.contains_key(&id)), d.node(id)) else {
            skipped.push(id);
            continue;
        };
        let ranges = src.ranges(by);
        count += ranges.len();
        if count > MAX_PIECES {
            return Err(EngineError::Other("Too many pieces to make at once".into()));
        }
        let pieces: Vec<TextObject> = ranges.into_iter().filter_map(|r| src.piece(r, by == By::Paragraphs, by != By::Glyphs)).collect();
        if pieces.is_empty() {
            skipped.push(id);
        } else {
            items.push((id, node.clone(), pieces));
        }
    }
    if items.is_empty() {
        return Err(EngineError::Other("Select horizontal point or area type whose text fits".into()));
    }
    let ids = replace_with_pieces(s, "Break Text", items)?;
    Ok(json!({ "ids": ids, "skipped": ids_json(&skipped) }))
}

fn split_text(s: &mut Session, _: &Value) -> Result<Value> {
    let Some((id, a, b)) = editing_range(s)? else {
        return Err(EngineError::Other("Click in type with a Type tool to split it".into()));
    };
    let d = &s.doc()?.doc;
    let threaded = d.text_threads.iter().any(|th| th.contains(&id));
    let (Some(src), Some(node)) = (Source::of(d, id, threaded), d.node(id).filter(|_| d.is_editable(id))) else {
        return Err(EngineError::Other("Select horizontal point or area type whose text fits".into()));
    };
    let text = &src.text;
    let (a, b) = (edit::floor_char(text, a.min(b)), edit::floor_char(text, a.max(b)));
    let cuts: Vec<(usize, usize)> = if a == b { vec![(0, a), (a, text.len())] } else { vec![(0, a), (a, b), (b, text.len())] };
    let pieces: Vec<TextObject> = cuts.into_iter().filter_map(|r| src.piece(r, true, true)).collect();
    if pieces.len() < 2 {
        return Err(EngineError::Other("Nothing to split at the cursor".into()));
    }
    let node = node.clone();
    let ids = replace_with_pieces(s, "Split Text at Cursor", vec![(id, node, pieces)])?;
    // The text edited is gone: the pieces stay selected.
    s.set_tool_option("stopEditing", &Value::Bool(true));
    Ok(json!({ "ids": ids }))
}

type ContourRefusals = Vec<(u64, &'static str)>;

fn cleanup_pieces(d: &Document, ids: Vec<NodeId>) -> (Vec<(Piece, &Node)>, ContourRefusals) {
    let mut skipped = Vec::new();
    let pieces = ids
        .into_iter()
        .filter_map(|id| match Piece::of(d, id) {
            Ok(piece) => piece,
            Err(reason) => {
                skipped.push((id.0, reason));
                None
            }
        })
        .collect();
    (pieces, skipped)
}

/// Settle each point text object's own appearance once for comparison.
fn settled_pieces(pieces: &[(Piece, &Node)]) -> HashMap<NodeId, Shared<Appearance>> {
    let mut settled = HashMap::new();
    for (_, node) in pieces {
        settled.entry(node.id).or_insert_with(|| {
            let mut appearance = node.appearance.clone();
            settle_appearance(&mut appearance, node.id.0);
            appearance
        });
    }
    settled
}

/// Whether two point text objects have the same settled appearance and compositing settings.
fn same_look(a: &Node, b: &Node, settled: &HashMap<NodeId, Shared<Appearance>>) -> bool {
    settled.get(&a.id).unwrap_or(&a.appearance) == settled.get(&b.id).unwrap_or(&b.appearance)
        && a.opacity == b.opacity
        && a.blend == b.blend
        && a.isolate == b.isolate
        && a.knockout == b.knockout
        && a.extras == b.extras
}

fn combine_text(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.combineText";
    let d = &s.doc()?.doc;
    let (mut pieces, skipped) = cleanup_pieces(d, target_texts(s, p, C)?);
    let settled = settled_pieces(&pieces);
    // Lines: pieces turned alike, as visible and as locked and looking alike, by baseline, then left
    // to right.
    pieces.sort_by(|x, y| x.0.at.y.total_cmp(&y.0.at.y).then(x.0.at.x.total_cmp(&y.0.at.x)));
    let mut lines: Vec<Vec<(&Piece, &Node)>> = vec![];
    for (piece, node) in &pieces {
        let fits = |l: &Vec<(&Piece, &Node)>| {
            l.first().is_some_and(|(f, n)| {
                f.joins(piece) && same_look(n, node, &settled) && (f.at.y - piece.at.y).abs() <= SAME_LINE * f.size.min(piece.size)
            })
        };
        match lines.iter_mut().find(|l| fits(l)) {
            Some(l) => l.push((piece, node)),
            None => lines.push(vec![(piece, node)]),
        }
    }
    // Runs along each line: a wide gap or an overlap starts another.
    let mut chains: Vec<Vec<&Piece>> = vec![];
    for mut l in lines {
        l.sort_by(|x, y| x.0.at.x.total_cmp(&y.0.at.x));
        let mut chain: Vec<&Piece> = vec![];
        for (piece, _) in l {
            if let Some(prev) = chain.last() {
                let gap = piece.at.x - prev.end;
                if gap > MAX_GAP * prev.size || gap < -MAX_OVERLAP * prev.size {
                    chains.push(std::mem::take(&mut chain));
                }
            }
            chain.push(piece);
        }
        chains.push(chain);
    }
    // Each run as one object, or as several where a piece can't keep its place joined.
    let mut made: Vec<(NodeId, TextObject, Vec<NodeId>)> = vec![];
    let mut tries = 0;
    'chains: for chain in chains {
        let mut rest: &[&Piece] = &chain;
        while rest.len() > 1 {
            let mut upto = rest.len();
            while let Some(part) = rest.get(..upto) {
                tries += part.len();
                if tries > MAX_JOIN_TRIES {
                    break 'chains;
                }
                match merge(part) {
                    Ok(m) => {
                        let gone = part.iter().skip(1).map(|p| p.id).collect();
                        if let Some(first) = part.first() {
                            made.push((first.id, m, gone));
                        }
                        break;
                    }
                    // A run of one stays as it is.
                    Err(k) if k <= 1 => {
                        upto = 1;
                        break;
                    }
                    Err(k) => upto = k,
                }
            }
            rest = rest.get(upto.max(1)..).unwrap_or_default();
        }
    }
    if made.is_empty() {
        let reason = skipped.first().map_or("Select two or more one-line point type objects on one baseline to combine", |(_, reason)| *reason);
        return Err(EngineError::Other(reason.into()));
    }
    let combined: usize = made.iter().map(|m| m.2.len()).sum();
    let ids: Vec<u64> = made.iter().map(|m| m.0.0).collect();
    s.edit("Combine Point Text", |d, sel| {
        let mut gone = vec![];
        for (id, mut t, others) in made {
            refresh_bounds(&mut t);
            if let Some(n) = d.node_mut(id) {
                n.kind = NodeKind::Text(Box::new(t));
            }
            gone.extend(others);
        }
        d.remove_many(&gone)?;
        let editable = d.editable();
        sel.set(ids.iter().map(|i| NodeId(*i)).filter(|id| editable(*id)));
        Ok(())
    })?;
    Ok(with_contour_scale_warning(json!({ "ids": ids, "combined": combined }), &skipped))
}

fn join_text(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.joinText";
    let d = &s.doc()?.doc;
    let (pieces, skipped) = cleanup_pieces(d, target_texts(s, p, C)?);
    // The piece top-left on the page sets the turn; the others turned like it, and as visible and as
    // locked, are read in that frame.
    let on_page = |p: &Piece| Affine::new([p.turn[0], p.turn[1], p.turn[2], p.turn[3], 0.0, 0.0]) * p.at;
    let first = pieces.iter().map(|(piece, _)| piece).min_by(|x, y| {
        let (a, b) = (on_page(x), on_page(y));
        a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x))
    });
    let mut kept: Vec<&Piece> = first.map(|f| pieces.iter().map(|(piece, _)| piece).filter(|p| f.joins(p)).collect()).unwrap_or_default();
    kept.sort_by(|x, y| x.at.y.total_cmp(&y.at.y).then(x.at.x.total_cmp(&y.at.x)));
    // Lines, top to bottom, by baseline; each line's pieces left to right.
    let mut lines: Vec<Vec<&Piece>> = vec![];
    for piece in kept {
        match lines.last_mut().filter(|l| l.first().is_some_and(|f| (f.at.y - piece.at.y).abs() <= SAME_LINE * f.size.min(piece.size))) {
            Some(l) => l.push(piece),
            None => lines.push(vec![piece]),
        }
    }
    for line in &mut lines {
        line.sort_by(|x, y| x.at.x.total_cmp(&y.at.x));
    }
    let joined: usize = lines.iter().map(Vec::len).sum();
    let (Some(top), true) = (lines.first().and_then(|l| l.first()).copied(), joined >= 2) else {
        let reason = skipped.first().map_or("Select two or more one-line point type objects to join", |(_, reason)| *reason);
        return Err(EngineError::Other(reason.into()));
    };
    let mut runs: Vec<vectorcraft_doc::TextRun> = vec![];
    // Each piece's first run, and where its first glyph is in its own text space.
    let mut heads: Vec<(usize, Point)> = vec![];
    let mut prev_y = None;
    for line in &lines {
        let y = line.first().map_or(top.at.y, |p| p.at.y);
        // The line keeps the distance from the baseline above as its leading.
        let leading = prev_y.map(|above| y - above).filter(|l: &f64| l.is_finite() && *l > 0.0);
        prev_y = Some(y);
        let last = |runs: &[vectorcraft_doc::TextRun]| runs.iter().rev().find(|r| !r.text.is_empty()).map(|r| r.style.clone()).unwrap_or_default();
        if !runs.is_empty() {
            runs.push(vectorcraft_doc::TextRun::new("\n", last(&runs)));
        }
        let start = runs.len();
        for (k, piece) in line.iter().enumerate() {
            let blank = runs.last().is_some_and(|r| r.text.ends_with(char::is_whitespace)) || piece.t.plain_text().starts_with(char::is_whitespace);
            if k > 0 && !blank {
                runs.push(vectorcraft_doc::TextRun::new(" ", last(&runs)));
            }
            heads.push((runs.len(), piece.pen));
            runs.extend(piece.t.runs.iter().cloned());
        }
        if let Some(l) = leading {
            for r in runs.iter_mut().skip(start) {
                r.style.leading = Some(l);
            }
        }
    }
    let mut m = top.t.clone();
    m.set_all_paras(ParaStyle { justify: Justify::Left, ..top.t.para.clone() });
    m.runs.clone_from(&runs);
    edit::normalize(&mut m.runs);
    m.ruby.clear();
    // The top-left piece's first glyph stays where it was.
    let [a, b, c, dd] = top.turn;
    let base = Affine::new([a, b, c, dd, 0.0, 0.0]) * Affine::translate(top.at.to_vec2());
    m.xf = base;
    let lay = layout(&m);
    let x0 = glyph_starting(&lay, 0).map_or(0.0, |g| g.x);
    m.xf = base * Affine::translate((-x0, 0.0));
    // Each piece's pattern tiles and placed gradients move with its characters; a space or return
    // added after it takes them as they are on its last character.
    let mut pens = std::collections::BTreeMap::new();
    for g in lay.glyphs.iter().filter(|g| g.len > 0) {
        pens.entry(g.byte).or_insert(g.origin);
    }
    let mut heads = heads.into_iter().peekable();
    let (mut byte, mut moved) = (0, Vec2::ZERO);
    for (i, r) in runs.iter_mut().enumerate() {
        if let Some((_, was)) = heads.next_if(|(run, _)| *run == i) {
            moved = pens.range(..=byte).next_back().map_or(Vec2::ZERO, |(_, now)| *now - was);
        }
        r.style.transform_placed_paints(Affine::translate(moved));
        byte += r.text.len();
    }
    snap_paints(&mut runs);
    edit::normalize(&mut runs);
    m.runs = runs;
    refresh_bounds(&mut m);
    let id = top.id;
    let gone: Vec<NodeId> = lines.iter().flatten().map(|p| p.id).filter(|g| *g != id).collect();
    let count = lines.len();
    s.edit("Join Point Text", |d, sel| {
        if let Some(n) = d.node_mut(id) {
            n.kind = NodeKind::Text(Box::new(m));
        }
        d.remove_many(&gone)?;
        sel.set([id].into_iter().filter(|id| d.is_editable(*id)));
        Ok(())
    })?;
    Ok(with_contour_scale_warning(json!({ "id": id.0, "joined": joined, "lines": count }), &skipped))
}

/// Remove the breaks `brk` at the bytes of `cuts` from `t`, each one that `cuts` marks becoming a
/// space → how many went. `styles`: the document's type styles.
fn apply_cuts(t: &mut TextObject, cuts: &[(usize, bool)], brk: char, styles: &TypeStyles) -> usize {
    let edits: Vec<_> = cuts.iter().map(|&(at, space)| (at, at + brk.len_utf8(), if space { " " } else { "" })).collect();
    edit::replace_plain_each(t, &edits, styles);
    cuts.len()
}

fn remove_breaks(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.removeBreaks";
    let (brk, label, none) = match text_param(p, "kind", C)? {
        Some("line") => ('\u{2028}', "Remove Line Breaks", "No line breaks to remove"),
        Some("paragraph") => ('\n', "Remove Paragraph Breaks", "No paragraph breaks to remove"),
        Some(other) => return Err(bad(C, format!("`kind` must be \"line\" or \"paragraph\", not {other:?}"))),
        None => return Err(bad(C, "missing `kind`")),
    };
    // The characters a Type tool has selected (after Select All in threaded text, all the text of
    // every frame of the story), else all the text of the selected type.
    let editing = if p.get("ids").is_some_and(|v| !v.is_null()) { None } else { editing_range(s)?.filter(|(_, a, b)| a != b) };
    let story = if editing.is_some() { editing_story(s) } else { vec![] };
    let d = &s.doc()?.doc;
    // Each type object with the breaks that go from it.
    let targets: Vec<(NodeId, Vec<(usize, bool)>)> = match editing {
        Some(_) if !story.is_empty() => story_cuts(d, &story, brk),
        Some((id, a, b)) => vec![(id, a.min(b), a.max(b))]
            .into_iter()
            .filter(|(id, ..)| d.is_editable(*id))
            .filter_map(|(id, a, b)| Some((id, break_cuts(&text_of(d, id)?.plain_text(), a, b, brk))))
            .collect(),
        None => {
            let ids = target_texts(s, p, C)?;
            // A threaded story whose frames are all among them is read as one text, once.
            let named: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
            let threads = thread_index(d);
            let mut done = std::collections::HashSet::new();
            // The threads already found not to be a story whose frames are all among them: their
            // other frames are read one at a time without going through the thread again.
            let mut partial = std::collections::HashSet::new();
            let mut out: Vec<(NodeId, Vec<(usize, bool)>)> = vec![];
            for &id in &ids {
                if !done.insert(id) {
                    continue;
                }
                let thread = threads.get(&id).copied();
                let story = match thread.filter(|i| !partial.contains(i)).and_then(|i| d.text_threads.get(i)) {
                    Some(frames) => crate::cmd::threads::story_in(d, frames, id),
                    None => vec![],
                };
                if !story.is_empty() && story.iter().all(|f| named.contains(f)) {
                    done.extend(story.iter().copied());
                    out.extend(story_cuts(d, &story, brk));
                } else if let Some(t) = text_of(d, id) {
                    // `id` is type, so the story of its thread is the same for each of its frames.
                    partial.extend(thread);
                    out.push((id, break_cuts(&t.plain_text(), 0, usize::MAX, brk)));
                }
            }
            out
        }
    };
    let count: usize = targets.iter().map(|(_, cuts)| cuts.len()).sum();
    if count == 0 {
        return Err(EngineError::Other(none.into()));
    }
    if count > MAX_BREAKS {
        return Err(EngineError::Other("Too many breaks to remove at once".into()));
    }
    let (removed, ids) = s.edit(label, |d, _| {
        let (mut removed, mut ids) = (0, vec![]);
        let styles = TypeStyles::of(d);
        for (id, cuts) in targets {
            let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { continue };
            let n = apply_cuts(t, &cuts, brk, &styles);
            if n > 0 {
                refresh_bounds(t);
                removed += n;
                ids.push(id.0);
            }
        }
        Ok((removed, ids))
    })?;
    Ok(json!({ "ids": ids, "removed": removed }))
}

/// Horizontal point type among the objects `p` names.
fn point_texts(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let d = &s.doc()?.doc;
    let ids: Vec<NodeId> =
        target_texts(s, p, cmd)?.into_iter().filter(|id| text_of(d, *id).is_some_and(|t| matches!(t.kind, TextKind::Point))).collect();
    if ids.is_empty() {
        return Err(EngineError::Other("Select point type".into()));
    }
    Ok(ids)
}

/// Replace the type objects of `changed` as one undo step labelled `label` → their ids.
fn set_texts(s: &mut Session, label: &str, changed: Vec<(NodeId, TextObject)>, reset_angle: bool) -> Result<Value> {
    let ids: Vec<u64> = changed.iter().map(|c| c.0.0).collect();
    s.edit(label, |d, _| {
        for (id, mut t) in changed {
            refresh_bounds(&mut t);
            if let Some(n) = d.node_mut(id) {
                n.kind = NodeKind::Text(Box::new(t));
                if reset_angle {
                    n.bbox_angle = 0.0;
                }
            }
        }
        Ok(())
    })?;
    Ok(json!({ "ids": ids }))
}

fn align_in_place(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.alignInPlace";
    let justify = match text_param(p, "align", C)? {
        Some("left") => Justify::Left,
        Some("center") => Justify::Center,
        Some("right") => Justify::Right,
        Some(other) => return Err(bad(C, format!("`align` must be \"left\", \"center\" or \"right\", not {other:?}"))),
        None => return Err(bad(C, "missing `align`")),
    };
    let ids = point_texts(s, p, C)?;
    let d = &s.doc()?.doc;
    let mut changed = vec![];
    for id in ids {
        let Some(t) = text_of(d, id).filter(|t| !t.vertical) else { continue };
        let mut n = t.clone();
        if realign_in_place(&mut n, None, justify) {
            changed.push((id, n));
        }
    }
    if changed.is_empty() {
        return Err(EngineError::Other("The point type is aligned that way already".into()));
    }
    set_texts(s, "Set Alignment, Keep Position", changed, false)
}

fn reset_transform(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.resetTextTransform";
    let scale = switch_or(p, "scale", false, C)?;
    let ids = point_texts(s, p, C)?;
    let d = &s.doc()?.doc;
    let mut changed = vec![];
    for id in ids {
        let Some(t) = text_of(d, id) else { continue };
        let [a, b, c, dd, _, _] = t.xf.as_coeffs();
        // The object's own axes: its width along its baseline, and its height square to it.
        let (sx, det) = (a.hypot(b), a * dd - b * c);
        if !(sx > 1e-12 && sx.is_finite() && det.is_finite() && det.abs() > 1e-12) {
            continue;
        }
        let sy = det.abs() / sx;
        let unscaled = |t: &TextObject| t.runs.iter().all(|r| r.style.h_scale == 100.0);
        let upright = b.abs() <= 1e-9 * sx && c.abs() <= 1e-9 * sy && a > 0.0 && dd > 0.0;
        if upright && (!scale || ((sx - sy).abs() <= 1e-9 * sy && unscaled(t))) {
            continue;
        }
        let mut n = t.clone();
        let w = if scale {
            n.runs.iter_mut().for_each(|r| r.style.h_scale = 100.0);
            sy
        } else {
            sx
        };
        // The centre of the text stays where it is.
        let centre = t.xf * layout(t).bounds.center();
        let turn = Affine::scale_non_uniform(w, sy);
        let now = turn * layout(&n).bounds.center();
        n.xf = Affine::translate(centre - now) * turn;
        changed.push((id, n));
    }
    if changed.is_empty() {
        return Err(EngineError::Other("The point type has no transform to reset".into()));
    }
    set_texts(s, "Reset Text Transform", changed, true)
}

/// Is the font `family` in `style` not available, so that the fallback font draws its type?
fn is_missing(db: &FontDb, family: &str, style: &str) -> bool {
    db.resolve(family, style).is_none_or(|(_, matched)| matched == FontMatch::Missing)
}

/// Is run `run` set in a font that isn't available, or does it keep a PostScript name that the face
/// drawing it doesn't have? The name of a run that a face the file carries draws (`embedded`) is not
/// checked. The parts of a composite font are for [`missing_parts`].
fn names_missing(db: &FontDb, run: &TextRun, embedded: bool) -> bool {
    if run.text.is_empty() || (run.inline.is_some() && edit::is_inline_text(&run.text)) {
        return false;
    }
    let st = &run.style;
    let Some((face, matched)) = db.resolve(&st.font_family, &st.font_style) else { return true };
    (matched == FontMatch::Missing && db.composite_font(&st.font_family).is_none())
        || st.font_postscript.as_ref().filter(|_| !embedded).is_some_and(|name| {
            let face = db.face_version(&st.font_family, &st.font_style, st.font_version.as_deref()).unwrap_or(face);
            !face.postscript_names().iter().any(|alias| alias.eq_ignore_ascii_case(name))
        })
}

/// For each run of `t`, the fonts of the composite parts that draw its characters, list markers, tab
/// leaders and Ruby readings. Runs drawn in a face the file carries use no parts.
/// Empty when no run names a composite font.
fn part_fonts(db: &FontDb, t: &TextObject) -> Vec<BTreeSet<FontName>> {
    if !t.runs.iter().any(|r| db.composite_font(&r.style.font_family).is_some()) {
        return vec![];
    }
    let parts_of = |r: &TextRun, text: &str| db.composite_fonts_for(&r.style.font_family, text).unwrap_or_default();
    let typed = |r: &TextRun| if r.inline.is_some() || r.text.is_empty() { vec![] } else { parts_of(r, &r.text) };
    let mut fonts: Vec<BTreeSet<FontName>> = t.runs.iter().map(|r| typed(r).into_iter().collect()).collect();
    for (found, marks) in fonts.iter_mut().zip(db.composite_control_fonts(t)) {
        found.extend(marks);
    }
    let places: HashMap<*const TextRun, usize> = t.runs.iter().enumerate().map(|(i, r)| (std::ptr::from_ref(r), i)).collect();
    db.for_each_composite_ruby(t, |run, reading| {
        if let Some(found) = places.get(&std::ptr::from_ref(run)).and_then(|i| fonts.get_mut(*i)) {
            found.extend(parts_of(run, reading));
        }
    });
    for (found, face) in fonts.iter_mut().zip(db.file_faces(t)) {
        if face.is_some() {
            found.clear();
        }
    }
    fonts
}

/// For each run of `t`, the unavailable families among its [`part_fonts`].
fn missing_parts(db: &FontDb, t: &TextObject) -> Vec<BTreeSet<FontName>> {
    let mut fonts = part_fonts(db, t);
    for found in &mut fonts {
        found.retain(|(family, style)| is_missing(db, family, style));
    }
    fonts
}

/// The font that Replace Missing Fonts sets type in.
struct Replacement {
    db: &'static FontDb,
    family: String,
    /// Whether it is a composite font, which a part of another one can't name.
    composite: bool,
}

/// The type of a document in missing fonts.
#[derive(Default)]
struct MissingType {
    /// The type on the layers with runs that take the replacement font themselves.
    ids: Vec<NodeId>,
    /// Whether type in opacity masks or in the art of symbols, patterns, brushes and graph designs has such runs.
    in_art: bool,
    /// The missing fonts of composite font parts that the other runs are drawn in.
    fonts: BTreeSet<FontName>,
    /// How many of the other runs are drawn in them.
    runs: usize,
}

impl Replacement {
    /// Whether each run of `t` takes the replacement font itself: it names a missing font, or the replacement
    /// is another composite font than its own, which lacks a part that the run is drawn in. `parts`: the
    /// [`missing_parts`] of `t`, read only when the replacement is a composite font.
    fn takes(&self, t: &TextObject, parts: &[BTreeSet<FontName>]) -> Vec<bool> {
        let in_part = |i: usize, r: &TextRun| {
            self.composite && parts.get(i).is_some_and(|fonts| !fonts.is_empty()) && !CompositeFont::same_name(&r.style.font_family, &self.family)
        };
        let file_faces = self.db.file_faces(t);
        let embedded = |i: usize| file_faces.get(i).is_some_and(Option::is_some);
        t.runs.iter().enumerate().map(|(i, r)| names_missing(self.db, r, embedded(i)) || in_part(i, r)).collect()
    }

    /// The runs of `t` that take the replacement font itself ([`Self::takes`]).
    fn taken(&self, t: &TextObject) -> Vec<bool> {
        let parts = if self.composite { missing_parts(self.db, t) } else { vec![] };
        self.takes(t, &parts)
    }

    /// The type of `d` in missing fonts: on its layers, in opacity masks and in the art of symbols, patterns,
    /// brushes and graph designs, hidden or locked type included, which exports name when its font is missing.
    fn find(&self, d: &Document) -> MissingType {
        let mut found = MissingType::default();
        for l in &d.layers {
            l.walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind
                    && self.find_in(t, &mut found)
                {
                    found.ids.push(n.id);
                }
            });
        }
        for (_, t, _) in art_texts_of(d, &StoredArt::read_with_type(d)) {
            found.in_art |= self.find_in(t, &mut found);
        }
        found
    }

    /// Adds the type of `t` in missing parts of composite fonts to `found` → whether a run of `t` takes the
    /// replacement font itself.
    fn find_in(&self, t: &TextObject, found: &mut MissingType) -> bool {
        let parts = missing_parts(self.db, t);
        let takes = self.takes(t, &parts);
        for (fonts, _) in parts.into_iter().zip(&takes).filter(|(fonts, taken)| !fonts.is_empty() && !**taken) {
            found.fonts.extend(fonts);
            found.runs += 1;
        }
        takes.contains(&true)
    }

    /// The style of the replacement font closest to `style`. A composite font's parts name their own styles,
    /// so there `style` stays.
    fn style(&self, style: &str) -> String {
        let face = if self.composite { None } else { self.db.face(&self.family, style) };
        face.map_or_else(|| style.to_string(), |f| f.style.clone())
    }

    /// Sets the runs of `t` that take the replacement font in it → how many there are.
    fn set_runs(&self, t: &mut TextObject) -> usize {
        let takes = self.taken(t);
        let mut runs = 0;
        for (r, _) in t.runs.iter_mut().zip(takes).filter(|(_, taken)| *taken) {
            r.style.font_style = self.style(&r.style.font_style);
            r.style.font_family.clone_from(&self.family);
            r.style.font_version = None;
            r.style.font_postscript = None;
            r.style.font_axes.clear();
            runs += 1;
        }
        edit::normalize(&mut t.runs);
        refresh_bounds(t);
        runs
    }

    /// `fonts` with the replacement font in the parts and character sets missing a family of `missing`. Each
    /// keeps its size, baseline and scales.
    fn set_parts(&self, fonts: &[CompositeFont], missing: &BTreeSet<FontName>) -> Vec<CompositeFont> {
        let mut fonts = fonts.to_vec();
        for f in &mut fonts {
            for class in CharClass::ALL {
                self.set_part(f.parts.get_mut(class), missing);
            }
            for set in &mut f.custom {
                self.set_part(&mut set.part, missing);
            }
        }
        fonts
    }

    /// Sets `part` in the replacement font when it names a family of `missing` that cannot draw it.
    fn set_part(&self, part: &mut CompositePart, missing: &BTreeSet<FontName>) {
        if missing.iter().any(|(family, _)| family.eq_ignore_ascii_case(&part.font)) && is_missing(self.db, &part.font, &part.style) {
            part.style = self.style(&part.style);
            part.font.clone_from(&self.family);
        }
    }
}

fn replace_fonts(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.replaceFonts";
    let default = CharStyle::default().font_family;
    let wanted = text_param(p, "font", C)?.filter(|f| !f.trim().is_empty()).unwrap_or(&default);
    let db = FontDb::global();
    // The composite fonts are the document's, whatever another session of this process registered last.
    let own_fonts = compositefonts::lend_active(s, db);
    // Any name of the family is stored as its own name, and a composite font as its own name.
    let known = family_to_set(db, wanted, "Regular", C)?;
    let (family, composite) = known.ok_or_else(|| font_unavailable(C, "the replacement font is not available"))?;
    let to = Replacement { db, family, composite };
    let d = &s.doc()?.doc;
    let found = to.find(d);
    // A part of a composite font can't name another composite font.
    let before = d.composite_fonts.to_vec();
    let after = if composite { before.clone() } else { to.set_parts(&before, &found.fonts) };
    if found.ids.is_empty() && !found.in_art && after == before {
        let message = if found.runs > 0 { "The missing fonts are parts of the replacement font" } else { "No fonts are missing" };
        return Err(EngineError::Other(message.into()));
    }
    drop(own_fonts);
    let changed = if after == before { vec![] } else { compositefonts::register(s, &before, &after) };
    let edited = s.edit("Replace Missing Fonts", |d, _| {
        let fonts = db.lend_document_composite_fonts(&before);
        let mut runs = if changed.is_empty() { 0 } else { found.runs };
        for id in &found.ids {
            if let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) {
                runs += to.set_runs(t);
            }
        }
        edit_art_texts_of(d, &|t| to.taken(t).contains(&true), &mut |t| runs += to.set_runs(t));
        drop(fonts);
        if !changed.is_empty() {
            let _fonts = db.lend_document_composite_fonts(&after);
            compositefonts::set_fonts(d, &after, &changed)?;
        }
        Ok(runs)
    });
    if !changed.is_empty() {
        compositefonts::sync(s);
    }
    let mut out = json!({ "runs": edited?, "font": to.family });
    if composite {
        // The replacement font can lack the fonts of some of its own parts.
        let _fonts = compositefonts::lend_active(s, db);
        let left = replacement_part_fonts(db, &s.doc()?.doc, &to.family);
        warn_set_fonts(&mut out, left.into_iter().map(|(family, style)| (family, style, None)).collect());
    }
    Ok(out)
}

/// The fonts of the parts that draw type set in the composite font `family` throughout `d`.
fn replacement_part_fonts(db: &FontDb, d: &Document, family: &str) -> BTreeSet<FontName> {
    let mut fonts = BTreeSet::new();
    let mut add = |t: &TextObject| {
        let uses_family = |r: &TextRun| CompositeFont::same_name(&r.style.font_family, family);
        if t.runs.iter().any(uses_family) {
            for (run, parts) in t.runs.iter().zip(part_fonts(db, t)) {
                if uses_family(run) {
                    fonts.extend(parts);
                }
            }
        }
    };
    for layer in &d.layers {
        layer.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                add(t);
            }
        });
    }
    for (_, t, _) in art_texts_of(d, &StoredArt::read_with_type(d)) {
        add(t);
    }
    fonts
}
