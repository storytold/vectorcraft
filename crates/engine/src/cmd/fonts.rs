//! Type → Find Font: the fonts a document uses (flagging missing ones), replacing one font with
//! another everywhere or in the selection, and selecting the text that uses a font. Also the fonts
//! available (the bundled and installed ones) and rescanning the installed fonts.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{FillRule, PathData, Rect, Shape, Vec2};
use serde_json::{Value, json};
use vectorcraft_brush::stored_art::StoredArt;
use vectorcraft_brush::{Brush, BrushLookup, Known};
use vectorcraft_color::Paint;
use vectorcraft_doc::{
    AppearanceItem, Digits, Document, Effect, ImageBlob, ImageObject, Node, NodeId, NodeKind, StrokeLayer, TextKind, TextObject, TextRun,
    VariantLookup,
};
use vectorcraft_render::effects::MeasuredClips;
use vectorcraft_render::effects::clips_partly;
use vectorcraft_text::TextLayout;

use super::compositefonts::{hidden_family_text, named_family};
use super::fileio::{HeldArt, HiddenArtwork};
use super::panelcmds::listed_artboards;
use super::select::on_artboard;
use super::typecmd::refresh_bounds;
use super::{CommandSpec, Result, Session, always, bad, cmd, has_doc, recorded_switch_or, str_param, switch_or};

mod kept;

pub(super) use kept::KeptType;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "text.fonts",
            "Fonts in Document",
            [],
            None,
            "{selectionOnly?} (the type in the opacity masks of the objects in scope and in the art of the symbols, patterns and brushes in scope included: all of the document's, a pattern swatch or brush that nothing paints with and the art of graph designs included, or those the selected objects show through their instances, paints, brushed strokes and 3D effects, where an Art brush and the tiles of a Pattern brush that are not corner tiles draw only the type in their patterns and opacity masks, and a 3D effect draws the symbols on faces the viewer sees; disabled masks too) → [{family, style, runs, objects, missing, status: exact|substitute|missing, resolved: {family, style}, missingGlyphs, version?: the installed version the type names (when it names one)}] sorted by name. A font is found by any of its names (ヒラギノ角ゴシック = Hiragino Sans) among the loaded and installed fonts; substitute: the family is there but not the style (resolved names the stand-in); missing: the family is unknown (the fallback family stands in); missingGlyphs: how many of the different characters its text is drawn in (capitals in All Caps and for the lowercase letters of Small Caps) the resolved font lacks (drawn by a fallback font). For a composite font, status is the worst among the parts that draw its base text and Ruby readings. missingGlyphs counts the characters those parts' fonts lack. A letter and its marks in one run are left out when the font draws them with composed letters. So is a bracket set right to left when the font has the one that mirrors it",
            has_doc,
            fonts
        ),
        cmd!(
            "text.replaceFont",
            "Replace Font",
            [],
            None,
            "{from: {family, style?}, to: {family (any of its names; stored as the font's own family name, a composite font's as its own name), style?}, selectionOnly?} (style omitted: every style of the family / keep the closest style); an unavailable replacement family is an error that includes any font folder problems, and so is a family whose own name a composite font of the document has, which hides that font; the type in the opacity masks of the objects in scope (disabled masks too) and in the art of the symbols, patterns and brushes in scope changes too (all of the document's and the art of its graph designs, or those the selected objects show through their instances, paints, brushed strokes and 3D effects, where an Art brush and the tiles of a Pattern brush that are not corner tiles draw only the type in their patterns and opacity masks, and a 3D effect draws the symbols on faces the viewer sees; every instance of a symbol and every object a pattern or brush paints follows); text that is hidden or locked, in a hidden or locked group or layer (or group of a symbol's, pattern's, brush's, graph design's or mask's art), in the mask of a hidden or locked object, or on a locked artboard keeps its font; when no run changes (text already set in the new font, or none to change), the document and its undo history stay as they are → {runs: the runs changed, skipped?: the text objects left in the font, warning?: text (some text was left in its font, or the style set isn't available: its type is drawn in the family's closest style), warningDetails?: [each warning by itself]}",
            has_doc,
            replace
        ),
        cmd!(
            "select.font",
            "Select Text by Font",
            [],
            None,
            "{family, style?, scope?: \"document\" (default) | {artboards: [index, …] (0-based whole numbers)} | {layers: [id, …] (layers or sublayers)}} select the text objects using the font, the instances of the symbols whose art uses it, the text whose inline graphics draw such a symbol, the objects painted with a pattern or brush whose art uses it (by a visible fill or stroke whose opacity is above 0, a stroke wider than 0, those of the frame or path of type included; a Scatter, Art or Pattern brush draws its art in place of the stroke's paint, an Art brush and the tiles of a Pattern brush that are not corner tiles only the type in their patterns and opacity masks), the objects with a visible 3D effect that draws such a symbol on a face the viewer sees and the objects whose opacity mask uses it (in type that is not hidden or locked in that art), that are not hidden or locked, in a hidden or locked group or layer, or on a locked artboard; a pattern swatch or brush that nothing paints with, a graph design's art or a layer's mask selects nothing; with scope, only those on one of the artboards (as All on Active Artboard takes them: their bounds overlap it or their center is on it) or in one of the layers → {count}",
            has_doc,
            select_font
        ),
        cmd!(
            query "text.fontList",
            "Font List",
            [],
            None,
            "{family?, style?} → {families: [names]}: the active document's composite fonts by name, then, sorted together, the bundled fonts, fonts added and the fonts installed on the system (none on the web), each the family's English (canonical) name for `text.setStyle` and documents (without the system's hidden families, whose names start with a dot, nor on macOS the installed families the system does not list as available; they still resolve by name). Preferences › Type › Show Font Names in English only changes the UI menu labels, not this list; with family: {family, styles: [names] (upright styles by weight, then italics; an error that includes any font folder problems when the family isn't available), axes: [{tag, name, min, default, max, value, hidden}] (a variable font's variation axes, the Character panel's Variable Font sliders, with `value` the setting of `style`, else of the first style; empty for a static font; `hidden`: the font asks for the axis not to be shown)}; either form adds `warnings: [lines]` when the `fonts` folder a desktop build reads most fonts from has problems (not found, written for another build, a font file missing, of another size or not a readable font)",
            always,
            font_list
        ),
        cmd!(
            query "text.similarFonts",
            "Show Similar Fonts",
            [],
            None,
            "{family (any of its names), limit?: whole number 1..100000 (default: all)} → {family: the family's own name, families: [names]}: the families `text.fontList` lists, ordered as a font menu's Show Similar Fonts orders them: the family itself first, then those that set the same script (Japanese, Thai or neither), then the others, each group nearest first by VectorCraft's own measure of the faces nearest an upright Regular (OS/2 PANOSE digits, weight and width classes, x-height, cap height and average character width, the italic angle, and the kind; a family that shares none of these numbers with it comes after those that share one); an error when the family isn't available or the font menus don't list it (including any font folder problems), or `limit` is not a whole number from 1 to 100000",
            always,
            similar_fonts
        ),
        cmd!(
            query "text.glyphCategories",
            "Glyph Categories",
            [],
            None,
            "{family, style?} the OpenType categories of the font's glyphs, what the Glyphs panel's Show menu lists after Alternates for Current Selection: from the font's GSUB table, the glyphs that the single, alternate, multiple and ligature substitutions of each kind's features give, each glyph once by id, in this order: `ligatures` (liga, dlig, hlig), `swashes` (swsh, cswh), `stylisticAlternates` (salt), `ss01` to `ss20`, `smallCaps` (smcp, c2sc), `ornaments` (ornm), `fractions` (frac, afrc, numr, dnom) and `figures` (lnum, onum, pnum, tnum); a kind without glyphs is left out; for fractions, a Format 3 chained context with 2 to 32 single-glyph input positions whose first lookup record calls a ligature lookup at position 0 adds a ligature glyph only if the ligature matches the start of the input sequence, and chained contexts in Formats 1 and 2 are not read → {family, style, categories: [{id, name?: a stylistic set's name in the font, glyphs: [glyph id]}]} (style omitted: the family's first style; an error that includes any font folder problems when the family or style isn't available)",
            always,
            glyph_categories
        ),
        cmd!(
            "text.rescanFonts",
            "Refresh Font List",
            [],
            None,
            "{} scan the system font folders again, for fonts installed, removed or saved again under the same file name since the app started; text in a font that became available redraws in it, text in a font whose file was saved again (another size or modification time) redraws in its new version unless the text names no version and an unchanged loaded file holds another version of the same family and style, and text in a family that was removed redraws in the fallback font (no fonts are installed on the web). The Type tool's caret or selected range follows the same characters in a threaded story. A partial range that can no longer be edited within one frame ends the selection, with a warning asking for a new selection. Another warning says when area type kept the shapes it wraps around because wrapping it again takes too much work → {families, faces, warning?, warningDetails?} (families listed, installed faces found; when both warnings apply, warning joins them and warningDetails lists each separately)",
            always,
            rescan
        ),
    ]
}

/// Text objects in scope: the selection's (and their descendants') or the whole document's, and
/// the objects among them that have an opacity mask (not the object whose mask is being edited:
/// its art is on the editing layer).
fn scope(s: &Session, selection_only: bool, selected: Option<&[NodeId]>) -> Result<(Vec<NodeId>, Vec<NodeId>)> {
    let st = s.doc()?;
    let editing = st.doc.mask_edit.map(|m| m.object);
    let (mut texts, mut masked) = (vec![], vec![]);
    let mut seen = HashSet::new();
    let mut add = |n: &vectorcraft_doc::Node| {
        n.walk(&mut |c| {
            if seen.insert(c.id) {
                if matches!(c.kind, NodeKind::Text(_)) {
                    texts.push(c.id);
                }
                if c.extras().mask.is_some() && Some(c.id) != editing {
                    masked.push(c.id);
                }
            }
        })
    };
    if selection_only {
        for id in selected.unwrap_or(&st.selection.objects) {
            if let Some(n) = st.doc.node(*id) {
                add(n);
            }
        }
    } else {
        for l in &st.doc.layers {
            add(l);
        }
    }
    Ok((texts, masked))
}

/// Whether `name` is the symbol being edited, whose art is on the editing layer.
fn being_edited(d: &Document, name: &str) -> bool {
    d.symbol_edit.as_ref().is_some_and(|e| e.symbol == name)
}

/// Whether `name` is the pattern being edited, whose tile art is on the editing layer.
fn pattern_being_edited(d: &Document, name: &str) -> bool {
    d.pattern_edit.as_ref().is_some_and(|e| e.pattern == name)
}

/// Whether fill or stroke `i` paints: it is visible, its opacity is above 0 and, a stroke, it is
/// wider than 0.
fn paints(i: &AppearanceItem) -> bool {
    i.visible() && i.opacity() > 0.0 && !matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0)
}

/// The patterns that paint `n` when it prints: those of its own fills and strokes and of `runs`,
/// its characters that draw. A fill or stroke of an image prints only with an effect that gives it
/// a shape.
fn printed_patterns<'a>(n: &'a Node, runs: &[&'a TextRun]) -> Vec<&'a str> {
    let image = matches!(n.kind, NodeKind::Image(_));
    let rows = n.appearance.items.iter().filter(|i| paints(i) && (!image || vectorcraft_doc::overprint::image_row_draws(i)));
    let mut out: Vec<&str> = rows.filter_map(|i| pattern_name(i.paint())).collect();
    if let NodeKind::Text(t) = &n.kind {
        let ruby = ruby_runs(t);
        out.extend(runs.iter().copied().flat_map(|r| drawn_run_paints(t, &ruby, r)).filter_map(pattern_name));
    }
    out
}

/// Whether `n` and everything in it are paths, images and meshes, without type in them or in anything they
/// draw with: an opacity mask, a brush, a pattern, or a symbol on a 3D effect. `in_blend`: a fill or stroke
/// that does not draw counts too, because a step of a blend can show it. `combined`: also without a clipping
/// path, compound shape or Pathfinder effect that can be too complex to combine.
fn draws_shapes_alone(n: &Node, combined: bool, in_blend: bool) -> bool {
    let children = match &n.kind {
        NodeKind::Path { .. } | NodeKind::Image(_) | NodeKind::Mesh(_) | NodeKind::RulerGuide { .. } => &[],
        NodeKind::Layer { children, .. }
        | NodeKind::Group { children, .. }
        | NodeKind::Compound { children, .. }
        | NodeKind::Blend { children, .. }
        | NodeKind::Envelope { content: children, .. }
        | NodeKind::Intertwine { children } => children.as_slice(),
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } | NodeKind::Repeat(_) | NodeKind::PlacedDocument(_) => return false,
    };
    let clips_by_art = || n.clips() && n.clipping_path().is_some_and(|c| c.holds_clip_overlap() || vectorcraft_doc::live::subtree_has_live(c));
    let in_blend = in_blend || matches!(n.kind, NodeKind::Blend { .. });
    let names_art = |i: &AppearanceItem| pattern_name(i.paint()).is_some() || matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
    n.extras().mask.is_none()
        && !vectorcraft_brush::has_brush(n)
        && printed_patterns(n, &[]).is_empty()
        && !(in_blend && n.appearance.items.iter().any(names_art))
        && vectorcraft_render::effects::graphic_symbols(n).is_empty()
        && !(combined && (cuts_members(n) || clips_by_art()))
        && children.iter().all(|c| draws_shapes_alone(c, combined, in_blend))
}

/// The patterns that paint the frame or path of type `n` when it prints.
fn type_path_patterns(n: &Node) -> Vec<&str> {
    drawn_type_path_appearance(n).into_iter().flat_map(|a| a.items.iter()).filter(|i| paints(i)).filter_map(|i| pattern_name(i.paint())).collect()
}

/// The name of pattern paint `p`.
fn pattern_name(p: &Paint) -> Option<&str> {
    match p {
        Paint::Pattern { pattern, .. } => Some(pattern.as_str()),
        _ => None,
    }
}

/// Whether `r` is laid out as an inline graphic: it has one and holds only its character.
fn draws_inline(r: &TextRun) -> bool {
    r.inline.is_some() && vectorcraft_text::edit::is_inline_text(&r.text)
}

/// The fill and, when it is wider than 0, the stroke of the characters of `r`.
fn run_paints(r: &TextRun) -> impl Iterator<Item = &Paint> {
    [Some(&r.style.fill), (r.style.stroke_width > 0.0).then_some(&r.style.stroke)].into_iter().flatten()
}

/// [`run_paints`] of run `r` of `t` when its characters draw with them. The characters of an
/// inline graphic draw no glyph: their fill and stroke paint only their underline and
/// strikethrough (not on a path or in vertical type, see `vectorcraft_text::decorations`) and the
/// ruby readings that layout draws with their run (`ruby`, as [`ruby_runs`] finds them).
fn drawn_run_paints<'a>(t: &TextObject, ruby: &HashSet<*const TextRun>, r: &'a TextRun) -> impl Iterator<Item = &'a Paint> {
    let drawn = !draws_inline(r) || inline_decorated(t, ruby, r);
    run_paints(r).filter(move |_| drawn)
}

/// The inline graphic runs of `t` that layout draws a ruby reading with. A reading takes the run
/// of the first base character on its line, and type on a path has no ruby. `t` is laid out only
/// when it has ruby and an inline graphic painted with a pattern.
fn ruby_runs(t: &TextObject) -> HashSet<*const TextRun> {
    let patterned = |r: &TextRun| draws_inline(r) && run_paints(r).any(|p| pattern_name(p).is_some());
    if t.ruby.is_empty() || !t.runs.iter().any(patterned) {
        return HashSet::new();
    }
    let lay = vectorcraft_text::laid_out(t);
    lay.ruby.iter().filter_map(|g| t.runs.get(g.run)).filter(|r| draws_inline(r)).map(std::ptr::from_ref).collect()
}

/// Whether inline graphic run `r` of `t` has an underline or strikethrough that draws, or a ruby
/// reading that layout draws with it (it is in `ruby`).
fn inline_decorated(t: &TextObject, ruby: &HashSet<*const TextRun>, r: &TextRun) -> bool {
    let bars = !t.vertical && !matches!(t.kind, TextKind::OnPath { .. });
    if bars && (r.style.underline || r.style.strikethrough) {
        return true;
    }
    ruby.contains(&std::ptr::from_ref(r))
}

/// The patterns that the fills and strokes of `n` that [`paints`] holds for name, and those of its characters
/// ([`character_patterns`]). Those of the frame or path of type are left out.
fn paint_patterns(n: &Node) -> Vec<&str> {
    let own = n.appearance.items.iter().filter(|i| paints(i)).filter_map(|i| pattern_name(i.paint()));
    own.chain(character_patterns(n)).collect()
}

/// The patterns that the characters of type `n` draw with: those of the character paints of the runs that
/// draw (as [`drawn_runs`] finds them: not the overset runs of area type or type on a path) where they draw
/// (as [`drawn_run_paints`] says).
fn character_patterns(n: &Node) -> Vec<&str> {
    let mut out = vec![];
    if let NodeKind::Text(t) = &n.kind
        && t.runs.iter().flat_map(run_paints).any(|p| pattern_name(p).is_some())
    {
        let ruby = ruby_runs(t);
        out.extend(drawn_runs(t).into_iter().flat_map(|r| drawn_run_paints(t, &ruby, r)).filter_map(pattern_name));
    }
    out
}

/// The fills and strokes that `n` draws: those that [`paints`] holds for, those of the frame or path of type
/// included. A guide draws none, and an image only those with an effect that gives them a shape.
fn drawn_rows(n: &Node) -> impl Iterator<Item = &AppearanceItem> {
    let image = matches!(n.kind, NodeKind::Image(_));
    let type_path = drawn_type_path_appearance(n).into_iter().flat_map(|a| a.items.iter());
    let rows = n.appearance.items.iter().chain(type_path);
    rows.filter(move |i| paints(i) && !n.is_guide() && (!image || vectorcraft_doc::overprint::image_row_draws(i)))
}

/// The strokes that `n` draws with a brush of its document: those of its [`drawn_rows`] that have a paint.
/// Those with the brush of a placed file are left out.
fn brushed_strokes(n: &Node) -> impl Iterator<Item = &StrokeLayer> {
    drawn_rows(n).filter(|i| !i.paint().is_none()).filter_map(|i| match i {
        AppearanceItem::Stroke(s) if s.brush.is_some() && s.brush_placement.is_none() => Some(s),
        _ => None,
    })
}

/// A tile of a brush.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Tile {
    /// The name of the brush.
    brush: String,
    /// The number of the tile ([`Brush::numbered_art`]).
    number: usize,
    /// The places, in the order of [`art_texts`], of the text objects of its art that strokes draw. Empty until
    /// [`Resources::expand`] fills it.
    texts: BTreeSet<u64>,
}

impl Tile {
    fn new(brush: &Brush, number: usize) -> Self {
        Self { brush: brush.name.clone(), number, texts: BTreeSet::new() }
    }

    /// The text objects of `art`, the stored art of the tile, that strokes draw.
    fn drawn_texts<'a>(&self, art: &'a Node) -> Vec<ArtText<'a>> {
        let mut texts = vec![];
        art_texts(art, true, &mut texts);
        (0..).zip(texts).filter(|(place, _)| self.texts.contains(place)).map(|(_, text)| text).collect()
    }
}

/// The children of `n` that draw by themselves: none of a compound path, which draws their outlines with its
/// own fills and strokes.
fn drawing_children(n: &Node) -> &[Arc<Node>] {
    match &n.kind {
        NodeKind::Compound { .. } => &[],
        _ => n.children().map(Vec::as_slice).unwrap_or_default(),
    }
}

/// The path that stroke `s` of `n` follows as it is stored: that of a path or compound path, or the frame or
/// path of type when `s` is a stroke of its appearance, which has no visible effects. `None` for any other
/// stroke.
fn stored_stroke_path(n: &Node, s: &StrokeLayer) -> Option<craft_geom::BezPath> {
    let NodeKind::Text(t) = &n.kind else { return n.stroke_path() };
    let type_path = drawn_type_path_appearance(n).filter(|a| !a.effects.iter().any(|e| e.visible))?;
    let own = type_path.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(stroke) if std::ptr::eq(stroke, s)));
    own.then(|| t.type_path_outline())?.map(|path| path.to_bezpath())
}

/// The brushes of document `d`, for the walks that go from a stroke to the art of its brush.
struct Brushes<'d> {
    d: &'d Document,
    library: BrushLookup,
}

impl<'d> Brushes<'d> {
    fn of(d: &'d Document) -> Self {
        Self { d, library: BrushLookup::default() }
    }

    /// The patterns that `n` draws with: those of its [`drawn_rows`] and of its characters
    /// ([`character_patterns`]). A brush with art of its own draws that art in place of the paint of its stroke.
    fn patterns_of<'n>(&self, n: &'n Node) -> Vec<&'n str> {
        let has_art = |s: &StrokeLayer| self.library.stroke(self.d, s).is_some_and(|brush| brush.has_art());
        let rows = drawn_rows(n).filter(|i| !matches!(i, AppearanceItem::Stroke(s) if has_art(s)));
        rows.filter_map(|i| pattern_name(i.paint())).chain(character_patterns(n)).collect()
    }

    /// The tiles that the brushed stroke `s` of `n` can draw ([`Brush::drawn_art`]).
    fn drawn_by(&self, n: &Node, s: &StrokeLayer) -> Vec<Tile> {
        let Some(brush) = s.brush.as_deref().and_then(|name| self.library.get(self.d, name)) else { return vec![] };
        brush.drawn_art(n, s, || stored_stroke_path(n, s)).into_iter().map(|(number, _)| Tile::new(&brush, number)).collect()
    }

    /// Every tile of the brushes, each with its art as strokes draw it ([`Brush::shown_art`]).
    fn shown(&self) -> Vec<(Tile, Node)> {
        let mut known = Known::new();
        let mut out = vec![];
        for brush in vectorcraft_brush::library(self.d) {
            for (number, art) in brush.numbered_art() {
                if let Some(art) = brush.shown_art(self.d, (number, art), &mut known) {
                    out.push((Tile::new(&brush, number), art));
                }
            }
        }
        out
    }

    /// The art of `tile` as strokes draw it ([`Brush::shown_art`]). The id of each text object in it is the
    /// object's place in the stored art, in the order of [`art_texts`].
    fn shown_tile(&self, tile: &Tile, known: &mut Known) -> Option<Node> {
        let brush = self.library.get(self.d, &tile.brush)?;
        let (_, art) = brush.numbered_art().into_iter().find(|(number, _)| *number == tile.number)?;
        let mut art = art.clone();
        let mut place = 0;
        each_text_node_mut(&mut art, true, &mut |n, _| {
            n.id = NodeId(place);
            place += 1;
        });
        brush.shown_art(self.d, (tile.number, &art), known)
    }
}

/// Adds the ids of the text objects that `n` draws, also in opacity masks, to `out`. The members of a
/// compound path draw nothing by themselves ([`drawing_children`]). Hidden and locked text counts.
fn drawn_text_ids(n: &Node, out: &mut BTreeSet<u64>) {
    if matches!(n.kind, NodeKind::Text(_)) {
        out.insert(n.id.0);
    }
    if let Some(m) = n.extras().mask.as_deref() {
        drawn_text_ids(&m.art, out);
    }
    for c in drawing_children(n) {
        drawn_text_ids(c, out);
    }
}

/// The symbols that the inline graphics in the type of `n` draw (as [`drawn_runs`] finds them: not
/// those in the overset runs of area type or type on a path).
fn inline_symbols(n: &Node) -> Vec<&str> {
    match &n.kind {
        NodeKind::Text(t) if t.runs.iter().any(draws_inline) => {
            drawn_runs(t).into_iter().filter(|r| draws_inline(r)).filter_map(|r| r.inline.as_ref().map(|art| art.symbol.as_str())).collect()
        }
        _ => vec![],
    }
}

/// The symbols that `n` draws on the face of a 3D effect: that of an instance, or those of the inline graphics of
/// type.
fn mapped_symbols(n: &Node) -> Vec<&str> {
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind { vec![symbol] } else { inline_symbols(n) }
}

/// The patterns that `n` draws on the face of a 3D effect: those of the fills and strokes of a path, a compound
/// path or type, and of its characters. A brushed stroke draws there with its paint.
fn mapped_patterns(n: &Node) -> impl Iterator<Item = &str> {
    let shape = matches!(n.kind, NodeKind::Path { clipping: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_));
    drawn_rows(n)
        .filter(move |i| shape && !matches!(i, AppearanceItem::Stroke(s) if !s.width.is_finite()))
        .filter_map(|i| pattern_name(i.paint()))
        .chain(character_patterns(n))
}

/// The symbols for which `wanted` holds whose art the 3D effects of `n` and of the type path it draws put on
/// faces the viewer sees. The shapes of the effects are worked out only when one of these symbols is named.
fn face_symbols(d: &Document, n: &Node, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    use vectorcraft_render::effects::{appearance_graphic_symbols, drawn_graphic_symbols};
    let named = |a: &vectorcraft_doc::Appearance| appearance_graphic_symbols(a).iter().any(|name| wanted(name));
    if !named(&n.appearance) && !drawn_type_path_appearance(n).is_some_and(named) {
        return vec![];
    }
    let mut symbols = drawn_graphic_symbols(d, n);
    symbols.retain(|name| wanted(name));
    symbols
}

/// Symbols and patterns, by name, and tiles of brushes: those whose art is in scope.
#[derive(Clone, Debug, Default)]
struct Resources {
    /// The symbols drawn as instances and inline graphics, whose art shows all it draws.
    symbols: BTreeSet<String>,
    /// The symbols drawn on the faces of 3D effects. Their art shows its type, its inline graphics, its instances
    /// and its pattern paints, and not its effects, brush art and opacity masks.
    mapped: BTreeSet<String>,
    patterns: BTreeSet<String>,
    tiles: BTreeSet<Tile>,
}

impl Resources {
    /// The symbols, patterns and brush tiles of a document whose art shows type for which `uses` holds
    /// ([`reaches`]), also through the instances, patterns, brushed strokes and opacity masks it holds. The
    /// pattern being edited is left out: its art is on the editing layer.
    fn using(brushes: &Brushes<'_>, uses: &impl Fn(&TextObject) -> bool) -> Self {
        let d = brushes.d;
        let mut found = Self::default();
        let tiles = brushes.shown();
        loop {
            let reached = |art: &Node| reaches(art, uses, &found, brushes, false);
            let symbols = d.symbols.iter().filter(|sym| !found.symbols.contains(&sym.name) && reached(&sym.art));
            let mapped = d.symbols.iter().filter(|sym| !found.mapped.contains(&sym.name) && reaches_mapped(&sym.art, uses, &found));
            let patterns = d
                .patterns
                .iter()
                .filter(|p| !pattern_being_edited(d, &p.name) && !found.patterns.contains(&p.name) && p.art.iter().any(|a| reached(a)));
            let drawn = tiles.iter().filter(|(tile, art)| !found.tiles.contains(tile) && reaches(art, uses, &found, brushes, true));
            let more = Self {
                symbols: symbols.map(|sym| sym.name.clone()).collect(),
                mapped: mapped.map(|sym| sym.name.clone()).collect(),
                patterns: patterns.map(|p| p.name.clone()).collect(),
                tiles: drawn.map(|(tile, _)| tile.clone()).collect(),
            };
            if more.is_empty() {
                return found;
            }
            found.symbols.extend(more.symbols);
            found.mapped.extend(more.mapped);
            found.patterns.extend(more.patterns);
            found.tiles.extend(more.tiles);
        }
    }

    /// Whether there is no resource in scope.
    fn is_empty(&self) -> bool {
        self.symbols.is_empty() && self.mapped.is_empty() && self.patterns.is_empty() && self.tiles.is_empty()
    }

    /// The tile `number` of the brush `name`, when it is one of them.
    fn tile(&self, name: &str, number: usize) -> Option<&Tile> {
        self.tiles.iter().find(|tile| tile.number == number && tile.brush == name)
    }

    /// Whether `n` itself shows one of them: it is an instance of the symbol, or its type has an inline
    /// graphic of it, or a 3D effect draws it on a face, or a fill or stroke it draws names the pattern or
    /// can draw the tile. What its opacity mask shows doesn't count.
    fn shown_by(&self, n: &Node, brushes: &Brushes<'_>) -> bool {
        let with_tile = |s: &&StrokeLayer| self.tiles.iter().any(|tile| s.brush.as_ref() == Some(&tile.brush));
        matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.symbols.contains(symbol))
            || inline_symbols(n).into_iter().any(|sym| self.symbols.contains(sym))
            || brushes.patterns_of(n).into_iter().any(|p| self.patterns.contains(p))
            || brushed_strokes(n).filter(with_tile).any(|s| brushes.drawn_by(n, s).iter().any(|tile| self.tiles.contains(tile)))
            || !face_symbols(brushes.d, n, |sym| self.mapped.contains(sym)).is_empty()
    }

    /// Adds what `n` itself shows: the symbol of an instance, the symbols of the inline graphics in
    /// its type, the symbols its 3D effects draw on faces the viewer sees, the patterns its paints name, the
    /// tiles its brushed strokes can draw, and what the art of its opacity mask shows (not hidden or locked
    /// objects of that art).
    fn add_own(&mut self, n: &Node, brushes: &Brushes<'_>) {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            self.symbols.insert(symbol.clone());
        }
        self.symbols.extend(inline_symbols(n).into_iter().map(str::to_string));
        self.mapped.extend(face_symbols(brushes.d, n, |_| true));
        self.patterns.extend(brushes.patterns_of(n).into_iter().map(str::to_string));
        self.tiles.extend(brushed_strokes(n).flat_map(|s| brushes.drawn_by(n, s)));
        if let Some(m) = n.extras().mask.as_deref() {
            self.add(&m.art, brushes);
        }
    }

    /// Adds what `n` and its descendants show, leaving out hidden or locked objects and what they
    /// hold.
    fn add(&mut self, n: &Node, brushes: &Brushes<'_>) {
        if !n.visible || n.locked {
            return;
        }
        self.add_own(n, brushes);
        for c in drawing_children(n) {
            self.add(c, brushes);
        }
    }

    /// Adds the symbols and patterns that `n` and its descendants draw on the face of a 3D effect
    /// ([`mapped_symbols`], [`mapped_patterns`]), leaving out hidden or locked objects and what they hold.
    fn add_mapped(&mut self, n: &Node) {
        if !n.visible || n.locked {
            return;
        }
        self.mapped.extend(mapped_symbols(n).into_iter().map(str::to_string));
        self.patterns.extend(mapped_patterns(n).map(str::to_string));
        for c in drawing_children(n) {
            self.add_mapped(c);
        }
    }

    /// Adds what the art of the symbols, patterns and brush tiles shows, visiting each resource once.
    /// Keeps the tiles that draw text and records the positions of the drawn text in each tile.
    /// Counts a variant of a symbol as its base symbol.
    fn expand(&mut self, brushes: &Brushes<'_>) {
        let d = brushes.d;
        let mut symbols: Vec<String> = self.symbols.iter().cloned().collect();
        let mut mapped: Vec<String> = self.mapped.iter().cloned().collect();
        let mut patterns: Vec<String> = self.patterns.iter().cloned().collect();
        let mut tiles: Vec<Tile> = self.tiles.iter().cloned().collect();
        let mut with_type = BTreeSet::new();
        let mut known = Known::new();
        let boxes = d.symbol_boxes();
        while !symbols.is_empty() || !mapped.is_empty() || !patterns.is_empty() || !tiles.is_empty() {
            let mut more = Resources::default();
            for name in symbols.drain(..) {
                if let Some(sym) = boxes.symbol(&name) {
                    more.add(&sym.art, brushes);
                }
            }
            for name in mapped.drain(..) {
                if let Some(sym) = boxes.symbol(&name) {
                    more.add_mapped(&sym.art);
                }
            }
            for name in patterns.drain(..) {
                for art in d.pattern(&name).map(|p| p.art.as_slice()).unwrap_or_default() {
                    more.add(art, brushes);
                }
            }
            for mut tile in tiles.drain(..) {
                if let Some(art) = brushes.shown_tile(&tile, &mut known) {
                    more.add(&art, brushes);
                    drawn_text_ids(&art, &mut tile.texts);
                    if !tile.texts.is_empty() {
                        with_type.insert(tile);
                    }
                }
            }
            symbols.extend(more.symbols.into_iter().filter(|name| self.symbols.insert(name.clone())));
            mapped.extend(more.mapped.into_iter().filter(|name| self.mapped.insert(name.clone())));
            patterns.extend(more.patterns.into_iter().filter(|name| self.patterns.insert(name.clone())));
            tiles.extend(more.tiles.into_iter().filter(|tile| self.tiles.insert(tile.clone())));
        }
        self.tiles = with_type;
        let variants = VariantLookup::default();
        self.symbols = self.symbols.iter().map(|name| variants.base_symbol(d, name).to_string()).collect();
        self.mapped = self.mapped.iter().map(|name| variants.base_symbol(d, name).to_string()).collect();
    }

    /// The symbols, patterns and brush tiles of `self` that are not in `other`.
    fn difference(&self, other: &Self) -> Self {
        Self {
            symbols: self.symbols.difference(&other.symbols).cloned().collect(),
            mapped: self.mapped.difference(&other.mapped).filter(|name| !other.symbols.contains(*name)).cloned().collect(),
            patterns: self.patterns.difference(&other.patterns).cloned().collect(),
            tiles: self.tiles.difference(&other.tiles).cloned().collect(),
        }
    }
}

/// The symbols, patterns and brush tiles that the selected objects of `s` show: those of the instances among
/// them and their descendants, the symbols their 3D effects draw on faces, the patterns their paints name and
/// the tiles their brushed strokes can draw
/// (also in the art of their opacity masks), and those that the art of these symbols, patterns and tiles
/// shows through objects that are not hidden or locked, nor in a hidden or locked group of the art. The
/// members of a compound path show none: the compound path's own fills and strokes paint them. Returned
/// as (all of them, those shown by objects the Selection tool can reach: not hidden or locked, as
/// `Document::editable` says).
fn selected_art(s: &Session, selected: Option<&[NodeId]>) -> Result<(Resources, Resources)> {
    let st = s.doc()?;
    let brushes = Brushes::of(&st.doc);
    let (mut all, mut open) = (Resources::default(), Resources::default());
    let editable = st.doc.editable();
    let members = super::docinfo::compound_members(st.doc.layers.iter().map(|l| &**l));
    for id in selected.unwrap_or(&st.selection.objects) {
        if let Some(n) = st.doc.node(*id) {
            n.walk(&mut |c| {
                if members.contains(&std::ptr::from_ref(c)) {
                    return;
                }
                all.add_own(c, &brushes);
                if editable(c.id) {
                    open.add_own(c, &brushes);
                }
            });
        }
    }
    drop(editable);
    all.expand(&brushes);
    open.expand(&brushes);
    Ok((all, open))
}

/// A text object found in art: its id, the text and whether it is open (neither it nor a group
/// around it, nor an object whose opacity mask holds it, is hidden or locked).
pub(super) type ArtText<'a> = (NodeId, &'a TextObject, bool);

/// Adds the text objects of `n` and its descendants, the art of their opacity masks included, to
/// `out`; each is open when `open` holds and [`ArtText`] says so.
fn art_texts<'a>(n: &'a Node, open: bool, out: &mut Vec<ArtText<'a>>) {
    collect_art_texts(n, open, true, out);
}

/// [`art_texts`], with the art of the opacity masks only when `masks` is set.
fn collect_art_texts<'a>(n: &'a Node, open: bool, masks: bool, out: &mut Vec<ArtText<'a>>) {
    let open = open && n.visible && !n.locked;
    if let NodeKind::Text(t) = &n.kind {
        out.push((n.id, &**t, open));
    }
    if masks && let Some(m) = n.extras().mask.as_deref() {
        collect_art_texts(&m.art, open, masks, out);
    }
    for c in n.children().map(Vec::as_slice).unwrap_or_default() {
        collect_art_texts(c, open, masks, out);
    }
}

/// Calls `f` on each text node in the order and with the open flag of [`art_texts`].
fn each_text_node_mut(n: &mut Node, open: bool, f: &mut impl FnMut(&mut Node, bool)) {
    let open = open && n.visible && !n.locked;
    if matches!(n.kind, NodeKind::Text(_)) {
        f(n, open);
    }
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        each_text_node_mut(Arc::make_mut(&mut m.art), open, f);
    }
    for c in n.children_mut().into_iter().flatten() {
        each_text_node_mut(Arc::make_mut(c), open, f);
    }
}

/// The text objects in the art of the opacity masks of the objects `masked` (each with whether
/// the object is open: when it isn't, none of its mask's text is).
fn mask_texts<'a>(d: &'a Document, masked: &[(NodeId, bool)]) -> Vec<ArtText<'a>> {
    let mut out = vec![];
    for (id, open) in masked {
        if let Some(m) = d.node(*id).and_then(|n| n.extras().mask.as_deref()) {
            art_texts(&m.art, *open, &mut out);
        }
    }
    out
}

/// The text objects in the art of `d`'s symbols, patterns, brushes and graph designs (with `only`, of
/// the symbols, patterns and brush tiles it names, the art of a pattern or tile read once however many
/// objects it paints, of a tile only the type that strokes draw, and of no graph design: the marks a graph
/// draws with one are objects of the graph), opacity masks in that art included, but for the symbols that `only`
/// has just on the faces of 3D effects ([`Resources::mapped`]). `brushes` are those of `d` with type in their art
/// ([`StoredArt::read_with_type`]). The symbol and the pattern being edited are left out: their art is on the
/// editing layer. So are the variants of dynamic symbols, whose type is their symbol's.
fn resource_texts<'a>(d: &'a Document, brushes: &'a StoredArt, only: Option<&Resources>) -> Vec<ArtText<'a>> {
    let mut out = vec![];
    for s in d.listed_symbols().filter(|s| !being_edited(d, &s.name)) {
        let full = only.is_none_or(|o| o.symbols.contains(&s.name));
        if full || only.is_some_and(|o| o.mapped.contains(&s.name)) {
            collect_art_texts(&s.art, true, full, &mut out);
        }
    }
    for p in d.patterns.iter().filter(|p| !pattern_being_edited(d, &p.name) && only.is_none_or(|o| o.patterns.contains(&p.name))) {
        for art in &p.art {
            art_texts(art, true, &mut out);
        }
    }
    for (name, number, art) in brushes.roots() {
        match only.map(|o| o.tile(name, number)) {
            Some(None) => {}
            Some(Some(tile)) => out.extend(tile.drawn_texts(art)),
            None => art_texts(art, true, &mut out),
        }
    }
    if only.is_none() {
        for g in &d.graph_designs {
            art_texts(&g.art, true, &mut out);
        }
    }
    out
}

/// The text objects in the art of `d`'s symbols (with `only`, of those it names), as
/// [`resource_texts`] finds them, each with whether it is open.
#[cfg(test)]
pub(super) fn symbol_texts<'a>(d: &'a Document, only: Option<&BTreeSet<String>>) -> Vec<(&'a TextObject, bool)> {
    let mut out = vec![];
    for s in d.listed_symbols().filter(|s| !being_edited(d, &s.name) && only.is_none_or(|o| o.contains(&s.name))) {
        art_texts(&s.art, true, &mut out);
    }
    out.into_iter().map(|(_, t, open)| (t, open)).collect()
}

/// Whether `n` or a descendant (with `masks`, the art of their opacity masks included) holds a text object for
/// which `wants(text, open)` holds, open as [`ArtText`] says.
fn wanted(n: &Node, open: bool, masks: bool, wants: &impl Fn(&TextObject, bool) -> bool) -> bool {
    let open = open && n.visible && !n.locked;
    matches!(&n.kind, NodeKind::Text(t) if wants(t, open))
        || (masks && n.extras().mask.as_deref().is_some_and(|m| wanted(&m.art, open, masks, wants)))
        || n.children().is_some_and(|ch| ch.iter().any(|c| wanted(c, open, masks, wants)))
}

/// Calls `f` on each text object of `n` and its descendants (with `masks`, the art of their opacity masks
/// included) for which `wants(text, open)` holds; only the nodes on the way to such text are copied.
fn edit_art(n: &mut Node, open: bool, masks: bool, wants: &impl Fn(&TextObject, bool) -> bool, f: &mut impl FnMut(&mut TextObject)) {
    let open = open && n.visible && !n.locked;
    if let NodeKind::Text(t) = &mut n.kind
        && wants(t, open)
    {
        f(t);
    }
    if masks
        && let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && wanted(&m.art, open, masks, wants)
    {
        edit_art(Arc::make_mut(&mut m.art), open, masks, wants, f);
    }
    for c in n.children_mut().into_iter().flatten() {
        if wanted(c, open, masks, wants) {
            edit_art(Arc::make_mut(c), open, masks, wants, f);
        }
    }
}

/// Calls `f` on each text object in the opacity masks of the objects `masked` (as [`mask_texts`]
/// finds them) for which `wants(text, open)` holds. Masks without such text are left as they are.
fn edit_mask_texts(d: &mut Document, masked: &[(NodeId, bool)], wants: &impl Fn(&TextObject, bool) -> bool, f: &mut impl FnMut(&mut TextObject)) {
    for (id, open) in masked {
        if d.node(*id).and_then(|n| n.extras().mask.as_deref()).is_some_and(|m| wanted(&m.art, *open, true, wants))
            && let Some(m) = d.node_mut(*id).and_then(|n| n.extras_if_any()).and_then(|e| e.mask.as_mut())
        {
            edit_art(Arc::make_mut(&mut m.art), *open, true, wants, f);
        }
    }
}

/// Calls `f` on each text object in the art of `d`'s symbols, patterns, brushes and graph designs (as
/// [`resource_texts`] finds them) for which `wants(text, open)` holds. Art without such text is left as it is.
fn edit_resource_texts(d: &mut Document, only: Option<&Resources>, wants: &impl Fn(&TextObject, bool) -> bool, f: &mut impl FnMut(&mut TextObject)) {
    let symbol = d.symbol_edit.as_ref().map(|e| e.symbol.clone());
    let pattern = d.pattern_edit.as_ref().map(|e| e.pattern.clone());
    // A variant takes its symbol's type again after the edit.
    let variants: BTreeSet<String> = d.variant_bases().into_keys().collect();
    for s in &mut d.symbols {
        let full = only.is_none_or(|o| o.symbols.contains(&s.name));
        if symbol.as_ref() != Some(&s.name)
            && !variants.contains(&s.name)
            && (full || only.is_some_and(|o| o.mapped.contains(&s.name)))
            && wanted(&s.art, true, full, wants)
        {
            edit_art(Arc::make_mut(&mut s.art), true, full, wants, f);
        }
    }
    for p in &mut d.patterns {
        if pattern.as_ref() != Some(&p.name) && only.is_none_or(|o| o.patterns.contains(&p.name)) {
            for art in &mut p.art {
                if wanted(art, true, true, wants) {
                    edit_art(Arc::make_mut(art), true, true, wants, f);
                }
            }
        }
    }
    if only.is_none() {
        for g in d.graph_designs.iter_mut().filter(|g| wanted(&g.art, true, true, wants)) {
            edit_art(Arc::make_mut(&mut g.art), true, true, wants, f);
        }
    }
    edit_brush_texts(d, only, wants, f);
}

/// [`edit_resource_texts`] for the art of `d`'s brushes alone. The stored brushes without such text stay
/// as they are stored.
fn edit_brush_texts(d: &mut Document, only: Option<&Resources>, wants: &impl Fn(&TextObject, bool) -> bool, f: &mut impl FnMut(&mut TextObject)) {
    let Ok(()) = StoredArt::read_with_type(d).edit(d, |name, number, art| {
        match only.map(|o| o.tile(name, number)) {
            None if wanted(art, true, true, wants) => edit_art(Arc::make_mut(art), true, true, wants, f),
            Some(Some(tile)) if tile.drawn_texts(art).iter().any(|(_, t, open)| wants(t, *open)) => {
                let mut place = 0;
                each_text_node_mut(Arc::make_mut(art), true, &mut |n, open| {
                    if tile.texts.contains(&place)
                        && let NodeKind::Text(t) = &mut n.kind
                        && wants(t, open)
                    {
                        f(t);
                    }
                    place += 1;
                });
            }
            _ => {}
        }
        Ok::<(), std::convert::Infallible>(())
    });
}

/// Every text object of `d` outside the objects of its layers: in the opacity masks of the
/// objects on its layers, and in the art of its symbols, patterns, brushes and graph designs (as
/// [`mask_texts`] and [`resource_texts`] find them, each mask's text open). `brushes` are those of `d`
/// with type in their art ([`StoredArt::read_with_type`]).
pub(super) fn art_texts_of<'a>(d: &'a Document, brushes: &'a StoredArt) -> Vec<ArtText<'a>> {
    let masked = masked_objects(d);
    let mut out = mask_texts(d, &masked);
    out.extend(resource_texts(d, brushes, None));
    out
}

/// Calls `f` on each text object of [`art_texts_of`] for which `wants(text)` holds.
pub(super) fn edit_art_texts_of(d: &mut Document, wants: &impl Fn(&TextObject) -> bool, f: &mut impl FnMut(&mut TextObject)) {
    let masked = masked_objects(d);
    edit_mask_texts(d, &masked, &|t, _| wants(t), f);
    edit_resource_texts(d, None, &|t, _| wants(t), f);
}

/// The objects on the layers of `d` that have an opacity mask (not the object whose mask is being
/// edited), each as open.
fn masked_objects(d: &Document) -> Vec<(NodeId, bool)> {
    let editing = d.mask_edit.map(|m| m.object);
    let mut out = vec![];
    d.walk(|n| {
        if n.extras().mask.is_some() && Some(n.id) != editing {
            out.push((n.id, true));
        }
    });
    out
}

/// A font as type names it: family, style and, when it names one, the installed version.
pub(super) type UsedFont = (String, String, Option<String>);

/// How a font is named in reports: family and style, then the version the type names, if any.
pub(super) fn font_label((family, style, version): &UsedFont) -> String {
    match version {
        Some(v) => format!("{family} {style} ({v})"),
        None => format!("{family} {style}"),
    }
}

/// The fonts (family, style, version) run `r` is drawn in: its own, or, set in a composite font,
/// the fonts of the parts its characters fall in ([`vectorcraft_text::FontDb::composite_fonts_for`]).
pub(super) fn run_fonts(r: &TextRun) -> Vec<UsedFont> {
    let parts = if r.inline.is_some() { None } else { vectorcraft_text::FontDb::global().composite_fonts_for(&r.style.font_family, &r.text) };
    match parts {
        Some(parts) => parts.into_iter().map(|(family, style)| (family, style, None)).collect(),
        None => vec![font_of(&r.style)],
    }
}

/// The fonts (family, style, version) the type in the layers, symbols, patterns, brushes and graph
/// designs of `d` is drawn in, the type in opacity masks included, a composite font's parts in place of
/// its name ([`run_fonts`]).
pub(super) fn used_fonts(d: &Document) -> BTreeSet<UsedFont> {
    let mut fonts = art_fonts(d, &[]);
    for g in &d.graph_designs {
        add_fonts(&g.art, &mut fonts);
    }
    fonts
}

/// The fonts (family, style, version) of the type in the layers, symbols, patterns and brushes of `d`
/// and in `art` (art read from a file, its resources in `d`), the type in opacity masks included. The
/// pattern being edited is read from the editing layer only. Graph designs are left out: the marks
/// the graphs draw with them are objects of the art.
pub(super) fn art_fonts(d: &Document, art: &[Node]) -> BTreeSet<UsedFont> {
    let mut fonts = BTreeSet::new();
    let patterns = d.patterns.iter().filter(|p| !pattern_being_edited(d, &p.name)).flat_map(|p| p.art.iter().map(|a| &**a));
    let brushes = StoredArt::read_with_type(d);
    let in_brushes = brushes.roots().map(|(_, _, art)| &**art);
    for n in d.layers.iter().map(|l| &**l).chain(d.symbols.iter().map(|s| &*s.art)).chain(patterns).chain(in_brushes).chain(art) {
        add_fonts(n, &mut fonts);
    }
    fonts
}

/// Adds the fonts of the type of `n` and its descendants, the type in opacity masks included, to
/// `fonts`.
fn add_fonts(n: &Node, fonts: &mut BTreeSet<UsedFont>) {
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            fonts.extend(type_fonts(t));
        }
    });
}

/// The fonts of all the runs of `t` ([`run_fonts`]), of the list markers and tab leaders at their
/// control characters, and of the Ruby readings over them, which a composite font can set in other
/// parts than their base text.
pub(super) fn type_fonts(t: &TextObject) -> BTreeSet<UsedFont> {
    let db = vectorcraft_text::FontDb::global();
    let _fonts = db.lend_placed_fonts(t);
    let marks = db.composite_control_fonts(t).into_iter().flatten();
    let parts = marks.chain(db.composite_ruby_fonts(t)).map(|(family, style)| (family, style, None));
    t.runs.iter().flat_map(run_fonts).chain(parts).collect()
}

/// Collect the composite part fonts for readings whose setting font changed.
pub(super) fn changed_ruby_fonts(t: &TextObject, before: &[TextRun]) -> impl Iterator<Item = UsedFont> + use<> {
    let db = vectorcraft_text::FontDb::global();
    let fonts = if db.has_composite_ruby(t) {
        let mut end = 0;
        let ends: Vec<_> = before
            .iter()
            .map(|r| {
                end += r.text.len();
                end
            })
            .collect();
        db.composite_ruby_fonts_where(t, |run, byte| {
            before.get(ends.partition_point(|&end| end <= byte)).is_some_and(|old| {
                let (a, b) = (&old.style, &run.style);
                !vectorcraft_doc::CompositeFont::same_name(&a.font_family, &b.font_family)
                    || a.font_style != b.font_style
                    || a.font_version != b.font_version
                    || a.file_font_id != b.file_font_id
                    || a.font_postscript != b.font_postscript
                    || a.font_axes != b.font_axes
            })
        })
    } else {
        BTreeSet::new()
    };
    fonts.into_iter().map(|(family, style)| (family, style, None))
}

/// The type of `d` that prints on pages showing `areas` (document space): the fonts (family, style,
/// version) it is set in, and the ids of the area type and type on a path among the objects of the
/// document whose text doesn't fit (not those in the art of symbols, opacity masks, patterns,
/// brushes or placed documents).
/// The type that prints is visible type on `layers` (the layers that print) but not on a template
/// layer (of area type and type on a path that don't fit, the runs that their layout draws),
/// where what it paints ([`vectorcraft_render::painted_bounds`], its effects applied) meets an area
/// inside the clipping paths around it, the type in the opacity masks and patterns of the objects
/// that print and in the pieces their brushes draw, and the type of the symbols that their
/// instances and inline graphics show.
/// The objects of a blend, envelope, repeat or compound path, or of a layer or group with effects,
/// fills or strokes of its own, are taken with it when what it paints meets an area, and so is the
/// art of a placed document (`d` as [`Document::with_placed_art`] gives it, for that art's
/// resources). Of a layer or group with shadows, glows, blurs, Feather or Rasterize as its only
/// appearance, those that these effects draw in an area are taken ([`Printed::spread_areas`]).
pub(super) fn printed_art(
    d: &Document,
    layers: &[Arc<Node>],
    areas: &[Rect],
    skip_overprints: Option<&dyn Fn(&Node) -> bool>,
    separations: bool,
) -> PrintedArt {
    let mut walk = Printed::for_layers(d, layers);
    walk.fallbacks = Some(PrintedFallbacks::default());
    walk.images = Some(BTreeMap::new());
    walk.skip_overprints = skip_overprints;
    walk.separations = separations;
    walk.children(layers, Some(&PrintAreas::Sheet(areas)));
    walk.into_art()
}

/// Collects the images and objects that an export writes across all layers. `areas` gives the
/// regions in document space, or `None` for the whole document. `hidden` selects which hidden
/// objects to include. `makes_image` identifies objects drawn into images with their raster
/// effects. With `omit_masks` or `omit_pattern_tiles`, the corresponding artwork counts only
/// inside a rasterized object.
pub(super) fn exported_art(
    d: &Document,
    areas: Option<&[Rect]>,
    hidden: HiddenArtwork,
    omit_masks: bool,
    omit_pattern_tiles: bool,
    makes_image: &dyn Fn(&Node) -> bool,
) -> PrintedArt {
    let mut walk = Printed::new(d);
    walk.fallbacks = Some(PrintedFallbacks::default());
    walk.images = Some(BTreeMap::new());
    walk.hidden = hidden;
    walk.omit_masks = omit_masks;
    walk.omit_pattern_tiles = omit_pattern_tiles;
    walk.makes_image = Some(makes_image);
    walk.children(&d.layers, areas.map(PrintAreas::Sheet).as_ref());
    walk.into_art()
}

pub(super) struct PrintedArt {
    pub fonts: BTreeSet<UsedFont>,
    pub overflow: BTreeSet<NodeId>,
    pub fallbacks: PrintedFallbacks,
    /// The pixels of the images that print, the whole art of opacity masks, patterns, brushes and
    /// symbols counted as printing with the objects that show it.
    pub images: Vec<PrintedImage>,
    /// Whether the document doesn't hold the pixels of an image that prints.
    pub missing_image: bool,
    /// Whether an object with raster effects that the output holds as images draws such an image.
    pub missing_in_effect: bool,
    /// The objects that print.
    pub objects: PrintedObjects,
    /// The pattern tiles drawn when the output replaces vector patterns with solid colors.
    pub raster_patterns: BTreeSet<String>,
}

/// The objects that print, by the ids they have in the document or in the placed file that holds them.
#[derive(Default)]
pub(super) struct PrintedObjects {
    pub ids: HashSet<NodeId>,
    /// The objects of placed files, and of the symbols and patterns that they draw, by the file's key.
    pub in_files: HashMap<String, HashSet<NodeId>>,
    /// The placed files that the document has read, and its symbols and patterns, that show in no art
    /// that prints.
    pub unshown: HashSet<SharedArt>,
}

/// Art that a document holds once and shows wherever it is used, by the key of the placed file or the
/// name of the symbol or pattern.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum SharedArt {
    File(String),
    Symbol(String),
    Pattern(String),
}

/// The pixels of an image that prints.
pub(super) struct PrintedImage {
    pub blob: ImageBlob,
    /// Whether an object with raster effects that the output holds as images draws it.
    pub in_effect: bool,
    /// Whether an object draws it colorized outside raster effects: the PDF writer decodes its pixels.
    pub colorized: bool,
}

/// The previews that art draws, each by the key of its image: a placed document has the same key whether it
/// is drawn as vectors or inside a raster effect.
#[derive(Default)]
pub(super) struct PrintedFallbacks {
    pub images: BTreeSet<String>,
    pub image_read_limit: BTreeSet<String>,
    pub placed: BTreeSet<String>,
    pub placed_read_limit: BTreeSet<String>,
    /// Placed documents past the limits of drawing that have no preview, so that nothing of them shows,
    /// by the key that the image of a preview would have.
    pub placed_left_out: BTreeSet<String>,
    /// Placed documents whose files are not in the document, so that nothing of them shows, by the same key.
    pub placed_without_file: BTreeSet<String>,
    /// Whether the art draws a placed document whose file is not mounted in the document: one past the
    /// limit of [`Document::with_bitmap_placed_art`], when that mounted only part of them.
    pub uninspected: bool,
}

/// Preview pixels used by the source art of an SVG effect image.
pub(super) fn rasterized_fallbacks(d: &Document, node: &Node) -> (PrintedFallbacks, BTreeSet<String>) {
    let mut walk = Printed::new(d);
    walk.fallbacks = Some(PrintedFallbacks::default());
    walk.mask_only = true;
    walk.raster_depth = Some(0);
    walk.raster_inputs = Some(BTreeSet::new());
    walk.node(node, None);
    (walk.fallbacks.unwrap_or_default(), walk.raster_inputs.unwrap_or_default())
}

/// The warnings of an export about the linked files that it draws from their previews, for `d` as
/// [`super::place::document::full_documents`] prepares it. `all` is what that gave for all the art
/// of the document: with none, there is nothing to look for. Only the previews in the art of `d`
/// over `areas` (document space; `None`: the whole of it) and in `extra`, art that the file holds
/// besides, count, found as [`printed_art`] finds them for Print. `held` says what the export writes besides
/// shown objects. The masks and tiles that it leaves out, and the layers of symbols and placed files that do
/// not print, count where halftones and the images that `images` tells of show them. The other warnings in
/// `all` are kept.
pub(super) fn drawn_preview_warnings(
    all: &[String],
    d: &Document,
    extra: &[Arc<Node>],
    areas: Option<&[Rect]>,
    (held, images): (HeldArt, EffectImages),
) -> Vec<String> {
    recounted_warnings(all, || drawn_fallbacks(d, (extra, false), areas, (held, images), None))
}

/// The objects that an export draws into images for their effects.
#[derive(Clone, Copy)]
pub(super) enum EffectImages {
    /// None: the file holds no images, or only the document's own.
    Never,
    /// Those with raster effects.
    RasterEffects,
    /// Those that SVG Tiny 1.2 preparation makes images of ([`super::rasterfx::tiny_svg_image`]).
    SvgTiny,
}

impl EffectImages {
    /// Whether an image or a halftone of an export of `d` draws the members of `n`, or its own fills and
    /// strokes.
    fn sample(self, d: &Document, n: &Node) -> bool {
        use super::rasterfx::{bakes_whole, raster_fx, tiny_svg_image, tiny_svg_paint_image};

        if vectorcraft_render::effects::addons::halftone::has_halftone(n) {
            return true;
        }
        match self {
            Self::Never => false,
            // What a clipping path paints is taken apart from the region it clips to.
            Self::RasterEffects if matches!(n.kind, NodeKind::Path { clipping: true, .. }) => {
                let mut paint = n.clone();
                paint.set_clipping_path(false);
                vectorcraft_render::effects::clip_paints(n) && !raster_fx(&paint).is_empty()
            }
            Self::RasterEffects => !raster_fx(n).is_empty(),
            Self::SvgTiny if !n.visible => self.sample(d, &Node { visible: true, ..n.clone() }),
            // The fills and strokes of a group can get an image without its members
            // ([`Printed::paint_drawn_as_image`]).
            Self::SvgTiny => {
                let paint_alone = matches!(&n.kind, NodeKind::Group { children, .. } if children.is_empty());
                tiny_svg_image(d, n, bakes_whole(n)) || paint_alone && tiny_svg_paint_image(d, n).is_some()
            }
        }
    }
}

/// `all` with its preview warnings replaced by those of what `count` finds. With none, nothing is counted.
fn recounted_warnings(all: &[String], count: impl FnOnce() -> PrintedFallbacks) -> Vec<String> {
    if all.is_empty() {
        return vec![];
    }
    let drawn = count();
    let mut warnings = super::print::fallback_warnings(&drawn);
    if drawn.uninspected {
        warnings.push("The preview warnings count only part of the placed artwork because the inspection reached its limit.".into());
    }
    warnings.extend(all.iter().filter(|w| !super::fileio::tells_of_previews(w)).cloned());
    warnings
}

/// The placed documents in the art of `d`, an SVG's art as it is written, that show nothing: those past the
/// limits of drawing that have no preview, and those whose files are not in the document.
pub(super) fn placed_left_out(d: &Document, held: HeldArt) -> (BTreeSet<String>, BTreeSet<String>) {
    if !super::links::with_brush_art(d).has_placed() {
        return Default::default();
    }
    let drawn = drawn_fallbacks(d, (&[], false), None, (held, EffectImages::SvgTiny), None);
    (drawn.placed_left_out, drawn.placed_without_file)
}

/// [`drawn_preview_warnings`] of output drawn in pixels, which reads placed files at any count up to
/// [`vectorcraft_doc::placed_document::MAX_DEPTH`] deep. Also counts the previews in the hidden source
/// images that the trace views of `trace_options` draw.
pub(super) fn drawn_bitmap_preview_warnings(
    all: &[String],
    d: &Document,
    extra: &[Arc<Node>],
    areas: Option<&[Rect]>,
    hidden: HiddenArtwork,
    trace_options: Option<&vectorcraft_render::RenderOptions>,
) -> Vec<String> {
    let held = (HeldArt::with_hidden(hidden), EffectImages::RasterEffects);
    recounted_warnings(all, || drawn_fallbacks(d, (extra, true), areas, held, trace_options))
}

/// The previews in the art of `d` and in `extra`, as [`drawn_preview_warnings`] counts them; with
/// `bitmap`, those of output drawn in pixels.
fn drawn_fallbacks(
    d: &Document,
    (extra, bitmap): (&[Arc<Node>], bool),
    areas: Option<&[Rect]>,
    (held, images): (HeldArt, EffectImages),
    trace_options: Option<&vectorcraft_render::RenderOptions>,
) -> PrintedFallbacks {
    let d = d.without_edit_modes();
    let d = d.with_open_fills_hidden();
    let _reads = d.nest_placed_reads();
    let scoped = vectorcraft_brush::with_placed_brushes(&d);
    let (mounted, incomplete) = if bitmap { scoped.with_bitmap_placed_art() } else { (scoped.with_placed_art(), false) };
    let layers = [&mounted.layers[..], extra].concat();
    // What the file leaves out still shows in the art that it draws into images and halftones.
    let samples = |n: &Node| images.sample(&mounted, n);
    let mut walk = Printed::for_layers(&mounted, &layers);
    walk.fallbacks = Some(PrintedFallbacks::default());
    walk.hidden = held.hidden;
    walk.omit_non_printing = !held.non_printing;
    walk.omit_masks = !held.masks;
    walk.omit_pattern_tiles = !held.tiles;
    if !(held.masks && held.tiles && held.non_printing) {
        // The walk looks for that art while it collects images.
        walk.images = Some(BTreeMap::new());
        walk.makes_image = Some(&samples);
    }
    walk.trace_options = trace_options;
    let areas = areas.map(PrintAreas::Sheet);
    walk.children(&mounted.layers, areas.as_ref());
    walk.children(extra, areas.as_ref());
    let mut fallbacks = walk.fallbacks.unwrap_or_default();
    fallbacks.uninspected &= incomplete;
    fallbacks
}

/// The warnings of an export that draws `layers` of `d` over `areas` (document space; `None`: the
/// whole of them) about the area type and type on a path that it draws and whose text doesn't fit,
/// found as [`printed_art`] finds them for Print (visible objects of the document that aren't on
/// a template layer), and about the compound shapes there that are too complex to combine. For an
/// export that writes the art past the pages and in clip groups whole (WMF, PICT, CMX): nothing it
/// draws is cut by a page's edge or a clipping path.
pub(super) fn whole_art_warnings(d: &Document, layers: &[Arc<Node>], areas: Option<&[Rect]>) -> Vec<String> {
    let mut walk = Printed { uncombined: Some(Uncombined::SHAPES), unclipped: true, ..Printed::for_layers(d, layers) };
    let areas = areas.map(PrintAreas::Sheet);
    for l in layers {
        walk.node(l, areas.as_ref());
    }
    let apart = walk.uncombined.and_then(Uncombined::shape_warning);
    let overflow: Vec<NodeId> = walk.overflow.into_iter().collect();
    super::typecmd::export_overflow_warning(&overflow).into_iter().chain(apart).collect()
}

/// The warning of an export that draws the art of `d` over `areas` (document space; `None`: the whole
/// of it), and the hidden art that `hidden` writes, about compound shapes too complex to combine. For
/// an export that writes the art in clip groups whole and gives no warning about type (DXF, DWG).
pub(super) fn members_apart_warning(d: &Document, areas: Option<&[Rect]>, hidden: HiddenArtwork) -> Option<String> {
    let mut walk = Printed { hidden, uncombined: Some(Uncombined::SHAPES), unclipped: true, ..Printed::new(d) };
    let areas = areas.map(PrintAreas::Sheet);
    for l in &d.layers {
        walk.node(l, areas.as_ref());
    }
    walk.uncombined.and_then(Uncombined::shape_warning)
}

/// The warnings of [`whole_art_warnings`], and the one about clipping paths too complex to combine, for
/// an export that clips and crops to `areas`, each one a page or file:
/// while File Handling › Warn When Type Runs Over an Artboard's Edge is on
/// ([`checking_type_edges`]), also the warning about the type whose glyphs run over the edge of
/// one of them, as the part past the edge isn't drawn (#3784). Type wholly outside every area, or
/// cut only by its own clipping paths, is left alone. While it is off, no type is measured.
pub(super) fn export_type_warnings(d: &Document, layers: &[Arc<Node>], areas: Option<&[Rect]>) -> Vec<String> {
    type_warnings(Printed::for_layers(d, layers), layers, areas)
}

/// The warning of an export with a clipping path that clips by only some of its members
/// ([`clips_partly`]).
const PARTIAL_CLIP: &str =
    "A clipping path is too complex to combine and clips by only some of its objects, so the export can show art that it should hide";

/// The warning of an export with a compound shape or a live Pathfinder effect that draws its members
/// instead of their combined shapes ([`leaves_members_apart`]).
const MEMBERS_APART: &str = "A compound shape or Pathfinder effect is too complex to combine, so the export shows its objects separately";

/// Does compound shape `n` of `d`, or `n` with a live Pathfinder effect, draw its members or letters as they are
/// ([`vectorcraft_render::effects::leaves_members_apart`])?
fn leaves_members_apart(d: &Document, n: &Node) -> bool {
    use vectorcraft_render::effects::{leaves_members_apart, measuring_effects, outline_object, stroke::without_lobe_fallback};

    let hook = |c: &Node| outline_object(Some(d), c);
    without_lobe_fallback(|| measuring_effects(|| leaves_members_apart(Some(d), n, Some(&hook))))
}

/// The art too complex to combine that [`Printed`] finds.
#[derive(Clone, Copy, Default)]
struct Uncombined {
    /// A clipping path clips by only some of its members ([`clips_partly`]).
    clip: bool,
    /// A compound shape or live Pathfinder effect draws the members apart ([`leaves_members_apart`]).
    shape: bool,
}

impl Uncombined {
    /// Where only compound shapes are looked for: a clipping path counts as found.
    const SHAPES: Self = Self { clip: true, shape: false };

    fn clip_warning(self) -> Option<String> {
        self.clip.then(|| PARTIAL_CLIP.to_owned())
    }

    fn shape_warning(self) -> Option<String> {
        self.shape.then(|| MEMBERS_APART.to_owned())
    }
}

/// What `walk` finds in `layers` over `areas`: the warnings about type that doesn't fit its frame,
/// about clipping paths and compound shapes too complex to combine, about Ruby readings left out
/// (when `walk` checks them) and, while [`checking_type_edges`] is on, about type that runs over the
/// edge of one of `areas`. The hidden art that `walk` enters ([`Printed::hidden`]) counts for each.
fn type_warnings<'a>(mut walk: Printed<'a>, layers: &[Arc<Node>], areas: Option<&'a [Rect]>) -> Vec<String> {
    walk.uncombined = Some(Uncombined::default());
    if TYPE_EDGES.get() {
        walk.pages = areas.unwrap_or_default();
    }
    let sheet = areas.map(PrintAreas::Sheet);
    for l in layers {
        walk.node(l, sheet.as_ref());
    }
    let uncombined = walk.uncombined.unwrap_or_default();
    let [overflow, cut] = [walk.overflow, walk.cut].map(|ids| ids.into_iter().collect::<Vec<NodeId>>());
    let mut warnings: Vec<String> = super::typecmd::export_overflow_warning(&overflow).into_iter().collect();
    warnings.extend(uncombined.clip_warning().into_iter().chain(uncombined.shape_warning()));
    if !walk.ruby_omitted.is_empty() {
        warnings.push("Ruby readings were omitted to keep text layout bounded".into());
    }
    warnings.extend(super::typecmd::export_edge_warning(&cut));
    warnings
}

thread_local! {
    /// File Handling › Warn When Type Runs Over an Artboard's Edge for the command running on this
    /// thread ([`checking_type_edges`]). Off, as the preference is by default.
    static TYPE_EDGES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with the exports it makes warning about type over the edges of their pages (`on`) or
/// not, and puts the earlier setting back. Every command runs inside it with the preference
/// ([`crate::Prefs::warn_type_over_artboard_edge`]); an export encoded outside a command (Export
/// As, Export for Screens, Show in Browser, a Background Export or Save) runs its encode in it with
/// the preference as it was when the export was prepared, and so does a frontend that measures an
/// export's warnings itself (a render for an agent).
pub fn checking_type_edges<T>(on: bool, f: impl FnOnce() -> T) -> T {
    /// Puts the enclosing setting back when `f` returns or unwinds.
    struct Restore(bool);

    impl Drop for Restore {
        fn drop(&mut self) {
            TYPE_EDGES.set(self.0);
        }
    }

    let _restore = Restore(TYPE_EDGES.replace(on));
    f()
}

/// Text warnings for an output area, including text rasterized before its writer lays it out.
/// `hidden`: the hidden objects the output holds.
pub(super) fn export_text_warnings(d: &Document, layers: &[Arc<Node>], areas: &[Rect], hidden: HiddenArtwork) -> Vec<String> {
    export_text_warnings_in(d, layers, Some(areas), hidden)
}

/// The output-area text warning walk, with `None` meaning the entire document and `Some([])`
/// meaning a selected output with no regions: [`export_type_warnings`], with the Ruby readings
/// left out to keep the layout bounded. The type in the symbols, patterns and scatter brushes
/// that the art of placed documents draws counts for the omitted Ruby readings. The warnings
/// also cover hidden artwork when the export includes it.
pub(super) fn export_text_warnings_in(d: &Document, layers: &[Arc<Node>], areas: Option<&[Rect]>, hidden: HiddenArtwork) -> Vec<String> {
    let _reads = d.nest_placed_reads();
    // Strokes in placed art draw with the brushes of their own file, and the documents placed in
    // the art of stored brushes are mounted too.
    let scoped = (d.has_placed() || d.unknown.contains_key(vectorcraft_brush::DOC_KEY)).then(|| {
        let mut scoped = d.clone();
        vectorcraft_brush::scope_placed_brushes(&mut scoped);
        scoped
    });
    let mounted = scoped.as_ref().unwrap_or(d).with_placed_art();
    type_warnings(Printed { check_ruby: true, hidden, ..Printed::for_layers(&mounted, layers) }, layers, areas)
}

/// The objects behind production findings. Resource art points to its first visible owner on
/// the canvas, so a finding can be located without selecting an id outside the layer tree.
#[derive(Default)]
pub(super) struct PreflightType {
    pub fonts: BTreeMap<UsedFont, BTreeSet<NodeId>>,
    pub overflow: BTreeSet<NodeId>,
    pub ruby_omitted: BTreeSet<NodeId>,
    pub images: BTreeMap<NodeId, NodeId>,
    pub fallbacks: PrintedFallbacks,
}

pub(super) fn preflight_type(d: &Document, layers: &[Arc<Node>], areas: &[Rect], check_fallbacks: bool) -> PreflightType {
    let mut walk = Printed::for_layers(d, layers);
    walk.preflight = Some(PreflightType::default());
    walk.fallbacks = check_fallbacks.then(PrintedFallbacks::default);
    walk.children(layers, Some(&PrintAreas::Sheet(areas)));
    let mut report = walk.preflight.unwrap_or_default();
    report.fallbacks = walk.fallbacks.unwrap_or_default();
    report
}

/// Which images in art draw their pixels.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ImagePixels {
    All,
    /// Those of the patterns that paint it: a 3D face draws its symbol's fills and strokes alone.
    InPatterns,
    /// None: a hidden clipping path draws outlines.
    None,
}

/// A document whose clipping paths make no copies, to measure objects in.
struct WithoutClipCopies {
    d: Document,
    /// The symbols of `d` by name, found once for all the objects.
    symbols: vectorcraft_doc::SymbolIndex,
    /// What the clipping paths of the objects lose.
    clips: MeasuredClips,
}

impl WithoutClipCopies {
    fn new((d, clips): (Document, MeasuredClips)) -> Self {
        let symbols = d.symbol_boxes().index();
        Self { d, symbols, clips }
    }
}

/// What becomes of the inline graphics in type.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum InlineArt {
    /// They are drawn, unless a 3D effect draws the type.
    Drawn,
    /// A 3D effect around the type builds its solid from the characters alone.
    LeftOut,
    /// They count also under a 3D effect: an object around the type can draw their outlines.
    Counted,
}

/// The art that an object's fills, strokes and effects draw from the document's resources.
#[derive(Default)]
struct PaintArt<'a> {
    /// The patterns that paint it.
    patterns: Vec<&'a str>,
    /// The symbols on the faces its 3D effects show.
    graphics: Vec<String>,
    /// Whether a visible stroke of it has a brush.
    brushed: bool,
}

impl PaintArt<'_> {
    fn is_empty(&self) -> bool {
        self.patterns.is_empty() && self.graphics.is_empty() && !self.brushed
    }
}

/// What the walk of a resource's art depends on besides the art: whether it paints, whether it
/// only shapes a mask, whether it is in a raster effect, whether overprinting images are omitted,
/// whether it only shapes a clipping region, which images draw their pixels, whether its strokes
/// count without their brushes, whether its brushes alone count, and what becomes of the inline
/// graphics in it.
type WalkState = (bool, bool, bool, bool, bool, ImagePixels, bool, bool, InlineArt);

/// [`Printed::in_effect`] and [`Printed::skip_overprints`] around an object.
#[derive(Clone, Copy, Default)]
struct Around<'a> {
    in_effect: bool,
    skip_overprints: Option<&'a dyn Fn(&Node) -> bool>,
}

/// The most objects made for the art of live objects and symbol instances in one walk
/// ([`Printed::live_brush_art`]).
const LIVE_BRUSH_ART: usize = 200_000;

/// The most times that one walk evaluates an operation with and without an object in it
/// ([`Printed::is_left_out`]).
const OPERATION_CHECKS: usize = 16;

/// `around` with `n`, one of the objects in its groups and layers, hidden. `None` when `n` is not among
/// them or is a clipping path, which clips while it is hidden too.
fn with_member_hidden(around: &Node, n: &Node) -> Option<Node> {
    if !matches!(around.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        return None;
    }
    let clip = around.clipping_path_index();
    let mut members = around.children()?.iter().enumerate().filter(|(i, _)| Some(*i) != clip);
    let (at, changed) = members.find_map(|(i, c)| {
        if !std::ptr::eq(&**c, n) {
            return with_member_hidden(c, n).map(|c| (i, c));
        }
        let mut hidden = n.clone();
        hidden.visible = false;
        Some((i, hidden))
    })?;
    let mut out = around.clone();
    *out.children_mut()?.get_mut(at)? = Arc::new(changed);
    Some(out)
}

/// The shared brush budget and source object IDs for a walk of the brushes in the art an object draws.
struct ReshapedBrushes {
    /// `None` when that art has the objects as the document holds them, whose brushes share no budget.
    room: Option<Rc<vectorcraft_render::BrushRoom>>,
    source_ids: Rc<HashSet<NodeId>>,
}

/// The walk of [`printed_art`].
struct Printed<'a> {
    d: &'a Document,
    /// The layers whose clipping path copies count.
    layers: &'a [Arc<Node>],
    /// `d`'s symbols, found by name. Each object is measured in boxes of its own made from these
    /// ([`vectorcraft_doc::SymbolBoxes::unmeasured`]).
    boxes: vectorcraft_doc::SymbolBoxes<'a>,
    /// [`Self::without_clip_copies`], once an object is measured.
    measured: std::cell::OnceCell<Option<WithoutClipCopies>>,
    /// Whether a group or layer around the object walked paints its shape, with the copies that the clipping
    /// paths in it make.
    paints_around: bool,
    /// The brushes of `d` that the strokes walked so far draw with.
    brushes: Rc<vectorcraft_brush::BrushLookup>,
    /// Whether the walk is among the objects of the document, not in art drawn for one.
    own: bool,
    fonts: BTreeSet<UsedFont>,
    /// The objects of the document whose text doesn't fit.
    overflow: BTreeSet<NodeId>,
    /// The visible objects whose Ruby readings exceeded the layout work bound.
    ruby_omitted: BTreeSet<NodeId>,
    /// The art too complex to combine among what was walked so far. `None` when that is not checked.
    uncombined: Option<Uncombined>,
    /// The compound shapes and the groups and layers with a Pathfinder effect around the object walked,
    /// and what is left of [`OPERATION_CHECKS`], while [`Printed::uncombined`] is checked.
    operations: Vec<Node>,
    operation_checks: Cell<usize>,
    /// The boxes in which the output shows the object walked next, where it is walked without areas
    /// because a group around it paints its members. `None` when they are not known.
    shown_in: Option<Rc<[Rect]>>,
    /// Whether the output writes the art in clip groups whole, also outside their clipping paths.
    unclipped: bool,
    /// Whether the walk is in a hidden object that the output writes.
    in_hidden: bool,
    /// The pages an export crops to (empty: none is checked), and the objects of the document whose
    /// glyphs run over the edge of one.
    pages: &'a [Rect],
    cut: BTreeSet<NodeId>,
    /// The clipping paths around the object walked, and how far the effects of the containers
    /// around it move it. Both are for `cut`.
    clips: Vec<Clip>,
    shift: Vec2,
    /// The group, layer or live object around the object walked that draws it elsewhere than it
    /// lies, as it draws it (the outermost one), for `cut`.
    drawn: Option<std::rc::Rc<Drawn>>,
    /// The symbols and patterns whose art was walked.
    symbols: BTreeSet<(String, WalkState)>,
    patterns: BTreeSet<(String, WalkState)>,
    /// The symbols walked as the instances with overrides draw them, with those overrides and the
    /// color a Repeater gives the instance.
    overridden: BTreeSet<(String, String, WalkState)>,
    preflight: Option<PreflightType>,
    check_ruby: bool,
    fallbacks: Option<PrintedFallbacks>,
    /// The pixels of the images that paint, by the address of their bytes, when they are collected.
    images: Option<BTreeMap<usize, PrintedImage>>,
    /// Overprinting colorized images that the writer omits.
    skip_overprints: Option<&'a dyn Fn(&Node) -> bool>,
    /// Whether the job prints separations, which omit such an image with its opacity mask.
    separations: bool,
    /// [`PrintedArt::missing_image`], while the images are collected.
    missing_image: bool,
    /// [`PrintedArt::missing_in_effect`], while the images are collected.
    missing_in_effect: bool,
    /// Whether the output holds the raster effects of an object, or of its frame or path of type, as
    /// images. `None`: it does with any raster effect.
    makes_image: Option<&'a dyn Fn(&Node) -> bool>,
    /// Whether the walk is in an object with such effects, while [`Printed::images`] are collected.
    in_effect: bool,
    /// Whether to skip opacity masks outside enclosing rasterized objects.
    omit_masks: bool,
    /// Whether to skip pattern tiles outside raster effects.
    omit_pattern_tiles: bool,
    /// Whether to skip layers that do not print, outside the symbols and placed files that images show.
    omit_non_printing: bool,
    /// Whether the output uses glyph outlines for every clipping region.
    count_clip_fonts: bool,
    /// What applies around the object being walked, without its own effects.
    around: Around<'a>,
    /// The objects that print of the document or placed file being walked, while the images are collected.
    objects: HashSet<NodeId>,
    /// [`PrintedObjects::in_files`].
    objects_in_files: HashMap<String, HashSet<NodeId>>,
    /// The keys of the placed files whose art was walked.
    files: BTreeSet<String>,
    /// Which images in the art being walked draw their pixels, for [`Printed::images`].
    pixels: ImagePixels,
    painting: bool,
    knockout: bool,
    mask_only: bool,
    /// Whether the walk is in a live object that only shapes a clipping region, which leaves out
    /// opacity masks and the art of paints and brushes.
    region_only: bool,
    /// Set inside an operation that replaces its members, such as a compound shape or Pathfinder effect.
    /// Counts what nested clip groups and clipped Repeaters clip without measuring it against the clip.
    region_cut: bool,
    /// How many objects the walk visited.
    #[cfg(test)]
    visits: usize,
    /// The current placement depth when checking artwork rendered as pixels for SVG.
    raster_depth: Option<usize>,
    /// While `d` is a placed file that a raster effect draws: the document mounted for output, and what
    /// the names of the resources of `d` start with there.
    placed_file: Option<(&'a Document, String)>,
    raster_inputs: Option<BTreeSet<String>>,
    owner: Option<NodeId>,
    /// The hidden objects the output writes, walked as if they were visible.
    hidden: HiddenArtwork,
    /// Whether the brushes of the object walked next don't count: a 3D effect around it draws strokes
    /// without them ([`vectorcraft_render::solid_hides_brushes`]), or the walk takes them from the art
    /// that the effects around it make ([`Printed::reshaped_members`]).
    unbrushed: bool,
    /// Holds the shared state when only the brushes in reshaped art count.
    brushes_only: Option<Rc<ReshapedBrushes>>,
    /// Whether the reshaped art being walked lies where the output draws it. The art of a symbol that
    /// is walked once for all its instances does not.
    placed: bool,
    /// What is left of [`LIVE_BRUSH_ART`], and the brush budget that all live objects and symbol
    /// instances share.
    live_left: Cell<usize>,
    live_room: Rc<vectorcraft_render::BrushRoom>,
    /// What becomes of the inline graphics in the object walked next.
    inline_art: InlineArt,
    trace_options: Option<&'a vectorcraft_render::RenderOptions>,
}

/// Intersect a query with the sheet, clip bounds and lower knockout art only as needed. Each
/// knockout adds a union of lower bounds; keeping those unions separate avoids fragmenting a
/// grid of crossing strips, even when the knockout itself contains other knockout groups.
/// Each query has a fixed budget for knockout intersection checks. If it needs more checks,
/// it returns true so Print keeps the warning.
enum PrintAreas<'a> {
    Sheet(&'a [Rect]),
    ImageClip(&'a PathData, &'a craft_geom::BezPath, Rect),
    Clip(Rect, Option<&'a Self>),
    TraceSide(TraceSide, Option<&'a Self>),
    Translated(Vec2, &'a Self),
    /// The placed art in the file's original coordinates, with the map to its parent.
    Placed(craft_geom::Affine, &'a Self),
    /// Art that effects around it draw again up to this far away.
    Spread(f64, &'a Self),
    Knockout(&'a KnockoutBounds, usize, &'a Self),
}

#[derive(Clone, Copy)]
struct TraceSide {
    to_area: craft_geom::Affine,
    source: Rect,
}

impl TraceSide {
    fn bounds(self) -> Rect {
        self.to_area.transform_rect_bbox(self.source)
    }

    fn meets(self, rect: Rect) -> bool {
        let back = self.to_area.inverse();
        !back.is_finite() || meets_rect(self.bounds(), rect) && meets_rect(self.source, back.transform_rect_bbox(rect))
    }
}

#[derive(Clone, Copy)]
struct PrintQuery {
    bounds: Rect,
    trace: Option<TraceSide>,
}

impl PrintQuery {
    fn meets(self, rect: Rect) -> bool {
        meets_rect(rect, self.bounds) && self.trace.is_none_or(|trace| trace.meets(rect.intersect(self.bounds)))
    }

    fn clipped(self, rect: Rect) -> Self {
        Self { bounds: self.bounds.intersect(rect), ..self }
    }

    fn mapped(self, xf: craft_geom::Affine) -> Self {
        Self { bounds: xf.transform_rect_bbox(self.bounds), trace: self.trace.map(|trace| TraceSide { to_area: xf * trace.to_area, ..trace }) }
    }
}

impl PrintAreas<'_> {
    /// Whether an effect of a container moves the art that is asked about.
    fn is_moved(&self) -> bool {
        match *self {
            Self::Sheet(_) | Self::ImageClip(..) => false,
            Self::Clip(_, parent) | Self::TraceSide(_, parent) => parent.is_some_and(Self::is_moved),
            Self::Translated(..) => true,
            Self::Placed(_, parent) | Self::Spread(_, parent) | Self::Knockout(_, _, parent) => parent.is_moved(),
        }
    }

    /// The box that the clipping paths right around the art leave, without the sheets.
    fn clip(&self) -> Option<Rect> {
        match *self {
            Self::Clip(rect, parent) => Some(parent.and_then(Self::clip).map_or(rect, |outer| rect.intersect(outer))),
            Self::TraceSide(trace, parent) => Self::Clip(trace.bounds(), parent).clip(),
            Self::Placed(xf, parent) => {
                let back = xf.inverse();
                parent.clip().filter(|_| back.is_finite()).map(|clip| back.transform_rect_bbox(clip))
            }
            Self::Spread(reach, parent) => parent.clip().map(|clip| clip.inflate(reach, reach)),
            Self::ImageClip(_, _, bounds) => Some(bounds),
            Self::Sheet(_) | Self::Translated(..) | Self::Knockout(..) => None,
        }
    }

    /// The boxes of the sheets in the coordinates of the art asked about, cut to the clips around it.
    fn boxes(&self) -> Vec<Rect> {
        match *self {
            Self::Sheet(rects) => rects.to_vec(),
            Self::ImageClip(_, _, bounds) => vec![bounds],
            Self::Clip(rect, None) => vec![rect],
            Self::Clip(rect, Some(parent)) => parent.boxes().into_iter().map(|b| b.intersect(rect)).collect(),
            Self::TraceSide(trace, parent) => Self::Clip(trace.bounds(), parent).boxes(),
            Self::Translated(offset, parent) => parent.boxes().into_iter().map(|b| b + -offset).collect(),
            Self::Placed(xf, parent) => {
                let back = xf.inverse();
                let boxes = if back.is_finite() { parent.boxes() } else { vec![] };
                boxes.into_iter().map(|b| back.transform_rect_bbox(b)).collect()
            }
            Self::Spread(reach, parent) => parent.boxes().into_iter().map(|b| b.inflate(reach, reach)).collect(),
            Self::Knockout(_, _, parent) => parent.boxes(),
        }
    }

    fn meets(&self, query: Rect) -> bool {
        let mut remaining = KNOCKOUT_INTERSECTION_LIMIT;
        self.meets_with_budget(PrintQuery { bounds: query, trace: None }, &mut remaining)
    }

    fn meets_with_budget(&self, query: PrintQuery, remaining: &mut usize) -> bool {
        match *self {
            Self::Sheet(rects) => rects.iter().any(|&rect| query.meets(rect)),
            Self::ImageClip(path, outline, bounds) => {
                query.meets(bounds) && {
                    let cut = bounds.intersect(query.bounds);
                    craft_geom::hit::fill_contains(outline, FillRule::NonZero, cut.center()) || craft_geom::hit::intersects_rect(path, cut)
                }
            }
            Self::Clip(rect, parent) => query.meets(rect) && parent.is_none_or(|p| p.meets_with_budget(query.clipped(rect), remaining)),
            Self::TraceSide(trace, parent) => {
                let rect = trace.bounds();
                let clipped = PrintQuery { trace: Some(trace), ..query.clipped(rect) };
                query.meets(rect) && trace.meets(clipped.bounds) && parent.is_none_or(|p| p.meets_with_budget(clipped, remaining))
            }
            Self::Translated(offset, parent) => parent.meets_with_budget(query.mapped(craft_geom::Affine::translate(offset)), remaining),
            Self::Placed(xf, parent) => parent.meets_with_budget(query.mapped(xf), remaining),
            Self::Spread(reach, parent) => {
                // Effects can draw beyond the source parallelogram.
                parent.meets_with_budget(PrintQuery { bounds: query.bounds.inflate(reach, reach), trace: None }, remaining)
            }
            Self::Knockout(lower, end, parent) => lower.index.meets(&lower.rects, end, query, parent, remaining, false),
        }
    }
}

fn meets_rect(rect: Rect, query: Rect) -> bool {
    rect.intersect(query).area() > 0.0 || rect.contains_rect(query)
}

struct KnockoutBounds {
    rects: Vec<(usize, Rect)>,
    index: KnockoutIndex,
}

impl KnockoutBounds {
    fn new(mut rects: Vec<(usize, Rect)>) -> Self {
        let index = KnockoutIndex::build(&mut rects, 0);
        Self { rects, index }
    }
}

/// Spatially partitioned bounds with their earliest stacking position, shared by the knockout
/// elements of a container. A query can skip whole branches above the element.
struct KnockoutIndex {
    bounds: Rect,
    first: usize,
    range: std::ops::Range<usize>,
    children: Option<Box<[Self; 2]>>,
}

impl KnockoutIndex {
    fn build(rects: &mut [(usize, Rect)], start: usize) -> Self {
        let bounds = rects.iter().map(|&(_, rect)| rect).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
        let first = rects.iter().map(|&(order, _)| order).min().unwrap_or(usize::MAX);
        let range = start..start + rects.len();
        let children = if rects.len() > 8 {
            let across = bounds.width() >= bounds.height();
            let center = |r: &Rect| if across { r.x0 * 0.5 + r.x1 * 0.5 } else { r.y0 * 0.5 + r.y1 * 0.5 };
            let mid = rects.len() / 2;
            rects.select_nth_unstable_by(mid, |a, b| center(&a.1).total_cmp(&center(&b.1)));
            let (left, right) = rects.split_at_mut(mid);
            Some(Box::new([Self::build(left, start), Self::build(right, start + mid)]))
        } else {
            None
        };
        Self { bounds, first, range, children }
    }

    fn meets(
        &self,
        rects: &[(usize, Rect)],
        end: usize,
        query: PrintQuery,
        parent: &PrintAreas<'_>,
        remaining: &mut usize,
        parent_checked: bool,
    ) -> bool {
        if self.first >= end {
            return false;
        }
        if !check_knockout_intersection(remaining) {
            return true;
        }
        if !query.meets(self.bounds) {
            return false;
        }
        let clipped = query.clipped(self.bounds);
        if (!parent_checked || clipped.bounds != query.bounds) && !parent.meets_with_budget(clipped, remaining) {
            return false;
        }
        if let Some(children) = &self.children {
            return children.iter().any(|child| child.meets(rects, end, clipped, parent, remaining, true));
        }
        rects[self.range.clone()].iter().any(|&(order, rect)| {
            order < end
                && (!check_knockout_intersection(remaining)
                    || clipped.meets(rect) && (rect.contains_rect(clipped.bounds) || parent.meets_with_budget(clipped.clipped(rect), remaining)))
        })
    }
}

const KNOCKOUT_INTERSECTION_LIMIT: usize = 4096;

fn check_knockout_intersection(remaining: &mut usize) -> bool {
    if *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    #[cfg(test)]
    KNOCKOUT_INTERSECTIONS.with(|count| count.set(count.get() + 1));
    true
}

#[cfg(test)]
thread_local! {
    static KNOCKOUT_INTERSECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The combined offset of visible effects that only translate their input.
fn print_move(n: &Node) -> Option<Vec2> {
    n.appearance.effects.iter().filter(|effect| effect.visible).try_fold(Vec2::ZERO, |offset, effect| {
        if effect.id != "distort.transform" {
            return None;
        }
        let (shift, copies) = vectorcraft_render::effects::transform_move(&effect.params)?;
        (copies == 0).then_some(offset + shift)
    })
}

fn translated_areas<'a>(areas: Option<&'a PrintAreas<'a>>, offset: Option<Vec2>) -> Option<PrintAreas<'a>> {
    areas.zip(offset).filter(|(_, offset)| *offset != Vec2::ZERO).map(|(areas, offset)| PrintAreas::Translated(offset, areas))
}

/// Whether the PDF writer draws the art that `n` shows, its patterns', symbols' and brushes'
/// included, as the document holds it: not generated by a live object, and in its own colors.
fn draws_art_as_is(n: &Node) -> bool {
    object_draws_art_as_is(n) && n.appearance.items.iter().all(|i| only_reshapes(i.effects()))
}

/// Whether the visible effects of `effects` only move or reshape what is drawn.
fn only_reshapes(effects: &[Effect]) -> bool {
    effects.iter().all(|e| !e.visible || vectorcraft_doc::overprint::reshapes_only(&e.id))
}

/// [`draws_art_as_is`] without the effects of the fills and strokes of `n`.
fn object_draws_art_as_is(n: &Node) -> bool {
    use NodeKind::{Compound, Group, Image, Layer, Path, SymbolInstance, Text};
    matches!(n.kind, Layer { .. } | Group { .. } | Path { .. } | Compound { .. } | Text(_) | Image(_) | SymbolInstance { .. })
        && only_reshapes(&n.appearance.effects)
        && n.extras().symbol_overrides.is_empty()
        && n.extras().repeater_color.is_none()
        && !vectorcraft_doc::symbol_overrides::repaints(n)
}

impl<'a> Printed<'a> {
    /// A walk of `d` among its own objects, nothing found yet.
    fn new(d: &'a Document) -> Self {
        Self::for_layers(d, &d.layers)
    }

    /// A walk of `layers` using the resources of `d`.
    fn for_layers(d: &'a Document, layers: &'a [Arc<Node>]) -> Self {
        let boxes = d.symbol_boxes();
        let brushes = vectorcraft_brush::BrushLookup::of(&boxes);
        Self {
            d,
            layers,
            boxes,
            measured: std::cell::OnceCell::new(),
            paints_around: false,
            brushes,
            own: true,
            fonts: BTreeSet::new(),
            overflow: BTreeSet::new(),
            ruby_omitted: BTreeSet::new(),
            uncombined: None,
            operations: Vec::new(),
            operation_checks: Cell::new(OPERATION_CHECKS),
            shown_in: None,
            unclipped: false,
            in_hidden: false,
            pages: &[],
            cut: BTreeSet::new(),
            clips: Vec::new(),
            shift: Vec2::ZERO,
            drawn: None,
            symbols: BTreeSet::new(),
            patterns: BTreeSet::new(),
            overridden: BTreeSet::new(),
            preflight: None,
            check_ruby: false,
            fallbacks: None,
            images: None,
            skip_overprints: None,
            separations: false,
            missing_image: false,
            missing_in_effect: false,
            makes_image: None,
            in_effect: false,
            omit_masks: false,
            omit_pattern_tiles: false,
            omit_non_printing: false,
            count_clip_fonts: false,
            around: Around::default(),
            objects: HashSet::new(),
            objects_in_files: HashMap::new(),
            files: BTreeSet::new(),
            pixels: ImagePixels::All,
            painting: true,
            knockout: d.page_knockout,
            mask_only: false,
            region_only: false,
            region_cut: false,
            #[cfg(test)]
            visits: 0,
            raster_depth: None,
            placed_file: None,
            raster_inputs: None,
            owner: None,
            hidden: HiddenArtwork::Omitted,
            unbrushed: false,
            brushes_only: None,
            placed: false,
            live_left: Cell::new(LIVE_BRUSH_ART),
            live_room: Rc::default(),
            inline_art: InlineArt::Drawn,
            trace_options: None,
        }
    }

    /// What the walk found.
    fn into_art(self) -> PrintedArt {
        let unshown = self.unshown();
        PrintedArt {
            fonts: self.fonts,
            overflow: self.overflow,
            fallbacks: self.fallbacks.unwrap_or_default(),
            images: self.images.unwrap_or_default().into_values().collect(),
            missing_image: self.missing_image,
            missing_in_effect: self.missing_in_effect,
            raster_patterns: if self.omit_pattern_tiles { self.patterns.into_iter().map(|(name, _)| name).collect() } else { BTreeSet::new() },
            objects: PrintedObjects { ids: self.objects, in_files: self.objects_in_files, unshown },
        }
    }

    /// [`PrintedObjects::unshown`]: the files, symbols and patterns of the document that the walk did
    /// not reach.
    fn unshown(&self) -> HashSet<SharedArt> {
        let instances = self.symbols.iter().map(|(name, _)| name.as_str());
        let symbols: HashSet<&str> = instances.chain(self.overridden.iter().map(|(name, ..)| name.as_str())).collect();
        let patterns: HashSet<&str> = self.patterns.iter().map(|(name, _)| name.as_str()).collect();
        let files = self.d.placed_files_where(|_| true).into_iter().filter(|key| !self.files.contains(key)).map(SharedArt::File);
        let left_symbols = self.d.symbols.iter().filter(|s| !symbols.contains(s.name.as_str())).map(|s| SharedArt::Symbol(s.name.clone()));
        let left_patterns = self.d.patterns.iter().filter(|p| !patterns.contains(p.name.as_str())).map(|p| SharedArt::Pattern(p.name.clone()));
        files.chain(left_symbols).chain(left_patterns).collect()
    }

    fn state(&self) -> WalkState {
        (
            self.painting,
            self.mask_only,
            self.in_effect,
            self.skip_overprints.is_some(),
            self.region_only,
            self.pixels,
            self.unbrushed,
            self.brushes_only.is_some(),
            self.inline_art,
        )
    }

    /// Whether the walk collects only what type and the brushes, patterns and symbols that can hold type
    /// add: neither images nor what a preflight reports, and not in a clipping region.
    fn looks_for_type_alone(&self) -> bool {
        self.fallbacks.is_none()
            && self.images.is_none()
            && self.preflight.is_none()
            && self.raster_inputs.is_none()
            && self.raster_depth.is_none()
            && !self.region_only
    }

    /// Whether the output draws `n` into an image with its raster effects ([`Printed::makes_image`]).
    fn drawn_as_image(&self, n: &Node) -> bool {
        self.images.is_some() && self.makes_image.map_or_else(|| !super::rasterfx::raster_fx(n).is_empty(), |makes| makes(n))
    }

    /// Whether an image holds the fills and strokes of `n`, for a group or layer also one without its members.
    fn paint_drawn_as_image(&self, n: &Node) -> bool {
        let alone = || {
            let mut paint = Node::group(n.id, vec![]);
            paint.visible = n.visible;
            paint.appearance.items = n.appearance.items.clone();
            self.drawn_as_image(&paint)
        };
        self.drawn_as_image(n) || self.images.is_some() && matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && alone()
    }

    /// Whether that image holds the members of `n` too. An export turns the fills and strokes that a
    /// group or layer among the objects of the document has of its own into art beside its members,
    /// so their effects leave the members out of the image. The art of symbols, patterns and opacity
    /// masks keeps such groups whole.
    fn members_drawn_as_image(&self, n: &Node) -> bool {
        use vectorcraft_render::effects::{has_geometry, has_pathfinder, paints};
        if !self.drawn_as_image(n) {
            return false;
        }
        let evaluated = || has_pathfinder(n) || has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(paints);
        if self.makes_image.is_none() || !self.own || !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || !evaluated() {
            return true;
        }
        let mut unpainted = n.clone();
        unpainted.appearance.items.clear();
        self.drawn_as_image(&unpainted)
    }

    /// Adds the fonts of `n` and its descendants that print, and the ids of those that don't fit
    /// while [`Printed::own`] is set: those whose bounds meet one of `areas`, or with `None` (in the
    /// art of a symbol, opacity mask, pattern or live object, for example) all of them but those
    /// outside the clipping path of a clip group.
    fn node(&mut self, n: &Node, areas: Option<&PrintAreas<'_>>) {
        let previous = (self.owner, self.pages, self.clips.len(), self.shift, self.drawn.clone());
        // Reshaped art changes the owner only when the ID belongs to the source group.
        if self.own && self.brushes_only.as_ref().is_none_or(|brushes| brushes.source_ids.contains(&n.id)) {
            self.owner = Some(n.id);
        }
        self.node_contents(n, areas, false);
        self.clips.truncate(previous.2);
        (self.owner, self.pages, self.shift, self.drawn) = (previous.0, previous.1, previous.3, previous.4);
    }

    fn node_contents(&mut self, n: &Node, areas: Option<&PrintAreas<'_>>, force_root: bool) {
        #[cfg(test)]
        {
            self.visits += 1;
        }
        // A template layer that shapes a clipping region adds only its fonts.
        if self.region_only && n.visible && n.is_template() {
            self.clip_fonts(n);
            return;
        }
        if (!n.visible && !force_root && !self.writes_when_hidden(n)) || n.is_template() {
            return;
        }
        let in_image = self.in_effect && !self.own;
        if self.omit_non_printing && !in_image && matches!(n.kind, NodeKind::Layer { printable: false, .. }) {
            return;
        }
        // A container is looked through only where it would be measured next, which reads all of it too.
        let looked_through = match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Mesh(_) => true,
            NodeKind::Layer { clip, .. } | NodeKind::Group { clip, .. } => {
                let paints = vectorcraft_render::effects::has_container_appearance(n);
                (*clip || areas.is_some()) && (paints || *clip && !self.unclipped)
            }
            _ => areas.is_some(),
        };
        if looked_through && self.looks_for_type_alone() && draws_shapes_alone(n, self.uncombined.is_some(), false) {
            return;
        }
        let painting = self.painting;
        let knockout = self.knockout;
        let in_effect = self.in_effect;
        let overprints = self.skip_overprints;
        let paints_around = self.paints_around;
        let around = std::mem::replace(&mut self.around, Around { in_effect, skip_overprints: overprints });
        if overprints.is_some() && (!draws_art_as_is(n) || (self.separations && vectorcraft_brush::has_brush(n))) {
            self.skip_overprints = None;
        }
        self.in_effect |= self.members_drawn_as_image(n);
        self.knockout = n.knocks_out(knockout);
        // Art that shapes a clipping region does so at any opacity.
        self.painting &= self.region_only || self.fallbacks.is_none() || n.opacity > 0.0;
        if self.painting || self.preflight.is_some() {
            let counted = (self.unbrushed, self.brushes_only.clone(), self.inline_art, self.placed);
            let in_hidden = self.in_hidden;
            self.in_hidden |= !n.visible;
            let (shown_in, operations) = (self.shown_in.clone(), self.operations.len());
            self.brushes_beneath_effects(n, areas);
            // That walk can take the boxes, which the walk of the contents reads.
            self.shown_in.clone_from(&shown_in);
            // Without the brushes, nothing is left of a walk of the brushes alone.
            if !(self.unbrushed && self.brushes_only.is_some()) {
                self.visible_contents(n, areas, in_effect);
            }
            self.shown_in = shown_in;
            self.operations.truncate(operations);
            (self.unbrushed, self.brushes_only, self.inline_art, self.placed) = counted;
            self.in_hidden = in_hidden;
        }
        self.painting = painting;
        self.knockout = knockout;
        self.in_effect = in_effect;
        self.skip_overprints = overprints;
        self.paints_around = paints_around;
        self.around = around;
    }

    /// Walks `art` of a resource or an opacity mask, which no group or layer around the object that shows it
    /// paints the shapes of. Findings go to that object.
    fn resource_art(&mut self, art: &Node, force_root: bool) {
        let own = std::mem::replace(&mut self.own, false);
        let paints_around = std::mem::replace(&mut self.paints_around, false);
        self.node_contents(art, None, force_root);
        self.paints_around = paints_around;
        self.own = own;
    }

    fn children(&mut self, children: &[Arc<Node>], areas: Option<&PrintAreas<'_>>) {
        for child in children {
            self.node(child, areas);
        }
        if !self.knockout || !self.painting || self.fallbacks.is_none() {
            return;
        }
        // Like the output renderer, use a zero-opacity element's artwork as the knockout
        // shape only when it can erase a lower element. Its own opacity mask is excluded.
        let elements = Node::knockout_elements(children);
        let knockout = |n: &Node| n.opacity <= 0.0 && !n.knockout_shape;
        let Some(last) = elements.iter().rposition(|n| knockout(n)).filter(|&i| i > 0) else { return };
        let lower = KnockoutBounds::new(
            elements[..last]
                .iter()
                .enumerate()
                .filter(|(_, n)| n.opacity > 0.0)
                .filter_map(|(i, n)| self.painted_bounds(n).map(|b| (i, b)))
                .filter(|(_, b)| b.area() > 0.0)
                .collect(),
        );
        let preflight = self.preflight.take();
        let old = std::mem::replace(&mut self.mask_only, true);
        let overprints = self.skip_overprints.take();
        for (order, n) in elements[..=last].iter().enumerate().skip(1) {
            if knockout(n) && lower.index.first < order {
                self.knockout_shape(n, &lower, order, areas);
            }
        }
        self.mask_only = old;
        self.skip_overprints = overprints;
        self.preflight = preflight;
    }

    fn knockout_shape(&mut self, n: &Node, lower: &KnockoutBounds, order: usize, areas: Option<&PrintAreas<'_>>) {
        let mut shape = n.clone().with_mask(None);
        shape.opacity = 1.0;
        let Some(bounds) = self.painted_bounds(&shape).filter(|b| b.area() > 0.0) else { return };
        let clipped = PrintAreas::Clip(bounds, areas);
        let overlap = PrintAreas::Knockout(lower, order, &clipped);
        if clipped.meets(bounds) && overlap.meets(bounds) {
            self.node(&shape, Some(&overlap));
        }
    }

    fn overset_text_findings(&mut self, n: &Node, area: &PrintAreas<'_>) {
        if !(self.preflight.is_some() || self.check_ruby) {
            return;
        }
        let NodeKind::Text(t) = &n.kind else { return };
        if !n.geometric_bounds().is_some_and(|bounds| area.meets(bounds)) {
            return;
        }
        let layout = vectorcraft_text::laid_out(t);
        if let (Some(report), Some(owner)) = (&mut self.preflight, self.owner) {
            if layout.overflow {
                report.overflow.insert(owner);
            }
            if layout.ruby_omitted {
                report.ruby_omitted.insert(owner);
            }
        }
        if self.check_ruby && layout.ruby_omitted {
            self.ruby_omitted.insert(self.owner.unwrap_or(n.id));
        }
    }

    /// Walks the hidden source image that the Image Trace view of `n` draws: in a Split view, the part
    /// left of the divider.
    fn trace_source(&mut self, n: &Node, areas: Option<&PrintAreas<'_>>) {
        let Some(opts) = self.trace_options else { return };
        let Some(source) = opts.trace_view_source(n).filter(|source| !source.visible) else { return };
        let left = opts.trace_split_source(n).map(|(to_area, source)| PrintAreas::TraceSide(TraceSide { to_area, source }, areas));
        self.node_contents(source, left.as_ref().or(areas), true);
    }

    fn visible_contents(&mut self, n: &Node, areas: Option<&PrintAreas<'_>>, enclosing_effect: bool) {
        // Masks and paint resources walk in their own context.
        let shown_in = self.shown_in.take();
        let unbrushed = std::mem::take(&mut self.unbrushed);
        let reshaped_brushes = self.brushes_only.take();
        let brushes_only = reshaped_brushes.is_some();
        let placed = std::mem::take(&mut self.placed);
        let inline_art = std::mem::replace(&mut self.inline_art, InlineArt::Drawn);
        // Separations hide inkless images along with their opacity masks.
        if self.separations
            && self.skip_overprints.is_some()
            && let NodeKind::Image(im) = &n.kind
            && self.skips_image(n, Self::image_colorized(n, self.d.image_blob(&self.d.shown_image(n, im))))
        {
            return;
        }
        // A layer or group with effects, fills or strokes of its own prints where they paint (moved,
        // shadowed…), drawn from its members' shapes.
        let moved = vectorcraft_render::effects::has_container_appearance(n);
        let container_clip = match &n.kind {
            NodeKind::Layer { clip, .. } | NodeKind::Group { clip, .. } => Some(*clip),
            _ => None,
        };
        let open = !moved && container_clip.is_some_and(|clip| !clip || self.unclipped);
        let bounds = (!open && (areas.is_some() || container_clip == Some(true))).then(|| self.written_bounds(n)).flatten();
        if let Some(a) = areas
            && !open
            && (!bounds.is_some_and(|b| a.meets(b)) || self.shadows_miss(n, a))
        {
            // Overset text paints nothing, but retain its output findings without recursing.
            if !brushes_only {
                self.overset_text_findings(n, a);
            }
            return;
        }
        self.leave_pages_not_crossed_by(bounds);
        self.enter_mask(n);
        // A hidden clipping path only shapes what it clips.
        if self.images.is_some() && self.painting && self.pixels != ImagePixels::None && !brushes_only {
            self.objects.insert(n.id);
        }
        // The art that its opacity mask, pattern paints and brushed strokes draw.
        let mask = n.extras().mask.as_deref().filter(|m| !m.disabled && !brushes_only && (!self.omit_masks || enclosing_effect));
        let drawn = match &n.kind {
            NodeKind::Text(t) => {
                let check_ruby = (self.preflight.is_some() || self.check_ruby) && !t.ruby.is_empty();
                laid_out_runs(t, check_ruby || vectorcraft_text::FontDb::global().has_composite_ruby(t))
            }
            _ => DrawnRuns::default(),
        };
        let own_paint = n.appearance.items.iter().any(|i| paints(i) && !i.paint().is_none());
        let (paint, frame) = self.paint_arts(n, &drawn.runs, (unbrushed, brushes_only));
        let reshaped = if unbrushed { None } else { self.reshaped_members(n) };
        let draws_art = !self.region_only && (mask.is_some() || !paint.is_empty() || !frame.is_empty());
        if draws_art && areas.is_none_or(|a| !open || self.meets(n, a)) {
            let clipped = (container_clip == Some(true) && paint.brushed)
                .then(|| self.own_paint_clip(n, reshaped.as_ref()))
                .flatten()
                .map(|bounds| PrintAreas::Clip(bounds, areas));
            self.drawn_art(
                n,
                mask.map(|m| &*m.art),
                (&paint, &frame),
                drawn.layout.as_deref(),
                clipped.as_ref().or(areas),
                reshaped_brushes.as_ref().map(|brushes| (brushes.room.as_deref(), placed)),
            );
        }
        // Each is found once: the art of a solid is built to answer.
        let solid = if unbrushed && inline_art != InlineArt::Drawn { None } else { self.shown_solid(n) };
        self.unbrushed = unbrushed || solid == Some(false);
        self.brushes_only = reshaped_brushes;
        self.inline_art = Self::inline_art_in(n, inline_art, solid.is_some());
        self.placed = placed;
        self.live_brushes(n, areas);
        if self.region_only && !matches!(n.kind, NodeKind::Text(_) | NodeKind::Blend { .. }) {
            self.region_contents(n);
            return;
        }
        match &n.kind {
            NodeKind::Text(t) => {
                self.note_uncombined(n, None, areas, shown_in.as_deref());
                self.text_contents(n, t, &drawn);
            }
            NodeKind::Image(im) => self.record_image(n, &self.d.shown_image(n, im)),
            // An instance whose overrides change its symbol's art draws that changed art.
            NodeKind::SymbolInstance { symbol, .. } if !n.extras().symbol_overrides.is_empty() => {
                // Each set of overrides of a symbol is walked once, so nested instances stay bounded.
                let overrides = format!("{:?} {:?}", n.extras().symbol_overrides, n.extras().repeater_color);
                if self.overridden.insert((symbol.clone(), overrides, self.state()))
                    && let Some(s) = self.boxes.symbol(symbol)
                {
                    self.resource_art(&vectorcraft_doc::symbol_overrides::instance_art(&s.art, n), true);
                }
            }
            NodeKind::SymbolInstance { symbol, .. } => self.symbol(symbol),
            NodeKind::PlacedDocument(p) => {
                if let Some(depth) = self.raster_depth {
                    self.rasterized_placement(p, depth);
                    return;
                }
                if !brushes_only && let (Some(report), Some(owner)) = (&mut self.preflight, self.owner) {
                    report.images.entry(n.id).or_insert(owner);
                }
                // The sheet is in output coordinates, while the placed children are still in
                // their original positions. Translate the sheet back for simple moves. Other
                // effects can change the children independently, so keep the outer bounds test.
                let offset = print_move(n);
                let shifted = translated_areas(areas, offset);
                let areas = offset.and(shifted.as_ref().or(areas));
                self.files.insert(p.key.clone());
                let own = std::mem::replace(&mut self.own, false);
                // The file's objects have ids of its own, which objects around it can have too.
                let around = std::mem::take(&mut self.objects);
                for art in self.placed_art(n, p) {
                    self.node(&art, areas);
                }
                let in_file = std::mem::replace(&mut self.objects, around);
                if !in_file.is_empty() {
                    self.objects_in_files.entry(p.key.clone()).or_default().extend(in_file);
                }
                self.own = own;
            }
            NodeKind::Blend { children, spec } => {
                // The steps can draw type of hidden keys and of hidden objects in the keys. In a clipping
                // region, no other walk reaches the hidden objects of a shown key.
                if self.region_only || self.hidden != HiddenArtwork::Included {
                    let own = std::mem::replace(&mut self.own, false);
                    vectorcraft_doc::blend::blend_steps_from_hidden(children, spec, |step| {
                        self.step_images(&step);
                        self.node_contents(&step, None, false);
                    });
                    self.own = own;
                }
                self.children(children, None);
            }
            NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } => {
                if let Some(art) = &reshaped {
                    self.reshaped_brushes(n, art, areas, Some(Rc::default()));
                }
                let offset = print_move(n);
                self.enter_drawn(n, moved, offset);
                self.enter_container(n, offset, children, *clip);
                // Of what a clipping path clips, a group or layer paints nothing.
                let paints_clip = self.paints_around || n.appearance.items.iter().any(vectorcraft_render::effects::draws);
                self.paints_around = paints_clip && !*clip;
                let around = areas;
                let shifted = translated_areas(areas, offset);
                let areas = shifted.as_ref().or(areas);
                // Exports crop the members of a painted group one by one unless an image holds them all.
                let crop_members = self.makes_image.is_some() && self.own && !self.in_effect;
                let whole = moved && (offset.is_none() || (own_paint && !crop_members));
                self.trace_source(n, if whole { None } else { areas });
                // A hidden clipping path still clips, with its type's glyph outlines.
                let mask = n.clipping_path().filter(|_| *clip);
                self.note_uncombined(n, mask.map(|c| &**c), around, shown_in.as_deref());
                self.enter_operation(n, offset, whole, around, shown_in.as_deref());
                let hidden_clip = mask.filter(|c| !c.visible && self.hidden != HiddenArtwork::Included);
                if self.count_clip_fonts
                    && hidden_clip.is_none()
                    && let Some(c) = mask
                {
                    self.clip_fonts(c);
                }
                if whole {
                    match (hidden_clip, mask) {
                        (Some(c), _) => self.clip_fonts(c),
                        (None, Some(c)) => self.template_clip_fonts(c, false, None),
                        (None, None) => {}
                    }
                    let spread = self.spread_areas(n, own_paint, areas);
                    self.children(children, spread.as_ref());
                    return;
                }
                // The measured bounds include the move. Bring them back to child coordinates
                // so the clip is intersected before the query is translated to its parent.
                let clipped =
                    bounds.filter(|_| *clip && !self.unclipped).map(|bounds| PrintAreas::Clip(bounds + -offset.unwrap_or(Vec2::ZERO), areas));
                let areas = clipped.as_ref().or(areas);
                if *clip && let Some((mask, rest)) = vectorcraft_doc::split_clipping_path(children) {
                    let rest: Vec<Arc<Node>> = rest.cloned().collect();
                    match hidden_clip {
                        Some(c) => self.clip_fonts(c),
                        None => {
                            // The walk measures the clipping path too.
                            self.paints_around = paints_clip;
                            let mask = self.measured_clip(n, mask);
                            self.template_clip_fonts(&mask, false, areas);
                            self.node(&mask, areas);
                            self.paints_around = false;
                        }
                    }
                    self.children(&rest, areas);
                } else {
                    self.children(children, areas);
                }
            }
            _ => {
                self.enter_live(n);
                self.children(n.children().map(Vec::as_slice).unwrap_or_default(), None);
            }
        }
    }

    /// Notes in [`Printed::uncombined`] whether type, group or layer `n`, which `mask` clips, is too
    /// complex to combine. One outside `areas` or the boxes `shown_in` ([`Printed::shown_in`]) is left
    /// out, and so are one whose members are drawn apart that [does not show](Self::is_left_out) and
    /// reshaped art that is walked for its brushes alone.
    fn note_uncombined(&mut self, n: &Node, mask: Option<&Node>, areas: Option<&PrintAreas<'_>>, shown_in: Option<&[Rect]>) {
        if self.brushes_only.is_some() {
            return;
        }
        let Some(mut found) = self.uncombined else { return };
        let past = |b: Rect| areas.is_some_and(|a| !a.meets(b)) || shown_in.is_some_and(|boxes| !boxes.iter().any(|&shown| meets_rect(shown, b)));
        let outside = || (areas.is_some() || shown_in.is_some()) && self.written_bounds(n).is_some_and(past);
        found.clip = found.clip || (mask.is_some_and(clips_partly) && !outside());
        found.shape = found.shape || (leaves_members_apart(self.d, n) && !outside() && !self.is_left_out(n));
        self.uncombined = Some(found);
    }

    /// Whether a compound shape or Pathfinder effect around `n` leaves the same art without `n`, as a Crop
    /// does whose front object `n` is not part of. It is not looked at for more than
    /// [`OPERATION_CHECKS`] such pairs, nor for a hidden object.
    fn is_left_out(&self, n: &Node) -> bool {
        use vectorcraft_render::effects::{measuring_effects, outline_object, pathfinder_children, stroke::without_lobe_fallback};

        let hook = |c: &Node| outline_object(Some(self.d), c);
        let art = |around: &Node| without_lobe_fallback(|| measuring_effects(|| pathfinder_children(Some(self.d), around, Some(&hook))));
        !self.in_hidden
            && self.operations.iter().any(|around| {
                let Some(without) = with_member_hidden(around, n) else { return false };
                let Some(left) = self.operation_checks.get().checked_sub(1) else { return false };
                self.operation_checks.set(left);
                art(around) == art(&without)
            })
    }

    /// Before the walk of the members of group or layer `n`, which lies in `areas` and in the boxes
    /// `shown_in` around it: keeps an operation of `n` for [`Printed::operations`], and where its members
    /// show for [`Printed::shown_in`]. That is known when `n` only moves its members by `offset` and fills
    /// them. `whole`: they are walked without areas.
    fn enter_operation(&mut self, n: &Node, offset: Option<Vec2>, whole: bool, areas: Option<&PrintAreas<'_>>, shown_in: Option<&[Rect]>) {
        if self.uncombined.is_none() {
            return;
        }
        if vectorcraft_render::effects::cuts_members(n) {
            self.operations.push(n.clone());
        }
        let only_fills = !n.appearance.has_drawn_stroke() && n.appearance.items.iter().all(|i| i.effects().iter().all(|e| !e.visible));
        let boxes = shown_in.map(<[Rect]>::to_vec).or_else(|| areas.filter(|_| whole).map(PrintAreas::boxes));
        self.shown_in = offset.filter(|_| only_fills).zip(boxes).map(|(offset, boxes)| boxes.into_iter().map(|b| b + -offset).collect());
    }

    /// The art that the fills, strokes and effects of `n` draw, whose characters `runs` draw, and that of
    /// its frame or path of type.
    fn paint_arts<'n>(&self, n: &'n Node, runs: &[&'n TextRun], (unbrushed, brushes_only): (bool, bool)) -> (PaintArt<'n>, PaintArt<'n>) {
        let mut paint = PaintArt { brushed: !unbrushed && vectorcraft_brush::has_brush(n), ..Default::default() };
        let mut frame = PaintArt { brushed: !unbrushed && type_path_has_brush(n), ..Default::default() };
        if !brushes_only {
            paint.patterns = printed_patterns(n, runs);
            paint.graphics = vectorcraft_render::effects::shown_graphic_symbols(self.d, n);
            frame.patterns = type_path_patterns(n);
            frame.graphics = type_path_graphic_symbols(self.d, n);
        }
        (paint, frame)
    }

    /// Adds the fonts of the `drawn` characters of type `n`, whether its text fits, and the art of its
    /// inline graphics.
    fn text_contents(&mut self, n: &Node, t: &TextObject, drawn: &DrawnRuns<'_>) {
        let brushes_only = self.brushes_only.is_some();
        if !brushes_only && drawn.layout.as_ref().is_some_and(|l| l.ruby_omitted) {
            if let (Some(p), Some(owner)) = (&mut self.preflight, self.owner) {
                p.ruby_omitted.insert(owner);
            }
            if self.check_ruby {
                self.ruby_omitted.insert(n.id);
            }
        }
        if !brushes_only && drawn.overflows {
            if self.own && !self.mask_only {
                self.overflow.insert(n.id);
            }
            if let (Some(p), Some(owner)) = (&mut self.preflight, self.owner) {
                p.overflow.insert(owner);
            }
        }
        self.note_cut_type(n);
        if !self.mask_only && !brushes_only {
            self.add_drawn_fonts(t, drawn);
        }
        // Inline graphics draw their symbols' art, which adds nothing to a clipping region.
        for &r in &drawn.runs {
            if !self.region_only
                && self.inline_art != InlineArt::LeftOut
                && let Some(art) = r.inline.as_ref().filter(|_| draws_inline(r))
            {
                self.symbol(&art.symbol);
            }
        }
    }

    /// Whether the art that a 3D effect of `n` builds from what `n` shows, such as its members, its
    /// symbol or its type with inline graphics, keeps the brush of a stroke. `None` when no 3D effect of
    /// `n` draws, and when nothing in `n` can have a brush or an inline graphic.
    fn shown_solid(&self, n: &Node) -> Option<bool> {
        let shows_art = match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Mesh(_) => false,
            NodeKind::Text(t) => t.runs.iter().any(draws_inline),
            _ => true,
        };
        if !shows_art || !vectorcraft_render::effects::exports_three_d(n) {
            return None;
        }
        let (changed, doc) = self.measured_art(n);
        vectorcraft_render::solid_keeps_brushes(doc, changed.as_ref().unwrap_or(n))
    }

    /// What becomes of the inline graphics in what `n` shows, `around` being the same for `n`. `solid`: a
    /// 3D effect of `n` draws it. A solid takes type as the outlines of its characters, without inline
    /// graphics. An envelope or Intertwine, a Pathfinder operation, a Vector Bevel, a clipping path, and the
    /// effects, fills and strokes of a container can take the graphics' outlines before a solid is built.
    fn inline_art_in(n: &Node, around: InlineArt, solid: bool) -> InlineArt {
        use vectorcraft_render::effects::{addons::halftone::has_halftone, has_geometry, has_pathfinder, has_vector_bevel};
        let clips_to_art = n.clipping_path().is_some_and(|c| !matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }));
        let drafted = has_vector_bevel(n) || has_halftone(n);
        if matches!(n.kind, NodeKind::Envelope { .. } | NodeKind::Intertwine { .. }) || clips_to_art || has_pathfinder(n) || drafted {
            return InlineArt::Counted;
        }
        if around != InlineArt::Drawn {
            return around;
        }
        if solid {
            return InlineArt::LeftOut;
        }
        let takes_outlines = !matches!(n.kind, NodeKind::Text(_)) && (has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(paints));
        if takes_outlines { InlineArt::Counted } else { InlineArt::Drawn }
    }

    /// The members of group or layer `n` as its geometry and Pathfinder effects leave them, without the
    /// art of its own fills and strokes. `None` without such effects, when nothing in `n` can have a
    /// brush, when `n` only shapes a clipping region, and for an object that the output draws through
    /// other art: a compound shape, or a group or layer in perspective, with a 3D effect, a Vector Bevel
    /// or a Vector Halftone. Also `None` when effects make more copies than the output draws, which then
    /// writes the members without them ([`Printed::painted_bounds`]). Crop Marks draw these members beside
    /// the marks.
    fn reshaped_members(&self, n: &Node) -> Option<Node> {
        use vectorcraft_render::effects;
        let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        if !container || self.region_only || !(effects::has_geometry(&n.appearance.effects) || effects::has_pathfinder(n)) {
            return None;
        }
        let other_art = effects::exports_three_d(n) || effects::has_vector_bevel(n) || effects::addons::halftone::has_halftone(n);
        if other_art || n.is_compound_shape() || n.projection().is_some() || !vectorcraft_render::can_hold_brush(&self.boxes.unmeasured(), n) {
            return None;
        }
        let (changed, doc) = self.measured_art(n);
        let n = changed.as_ref().unwrap_or(n);
        let evaluated = |n: &Node| {
            let art = || effects::measuring_three_d_members(|| effects::evaluate_container_rows(Some(doc), n, |_| false));
            if !effects::holds_copying_effects(n) {
                return art();
            }
            let mut left = vectorcraft_doc::live::max_generated().saturating_mul(4);
            vectorcraft_doc::live::with_inner_placement_work(&mut left, || (effects::measuring_effects(art), 0))?.0
        };
        if effects::has_crop_marks(n) {
            let mut object = n.clone();
            object.appearance.effects.retain(|e| e.id != effects::CROP_MARKS);
            return evaluated(&object);
        }
        evaluated(n)
    }

    /// Adds the art of the brushes in `n` where the output draws them, when `n` draws its art again in
    /// place or around it ([`vectorcraft_render::beneath_effects`]), when its Vector Bevel or 3D effect
    /// keeps brushes ([`Printed::kept_brushes`]), and when it is a placed document, whose brushes follow
    /// their paths in the coordinates of the file. The walk of `n` itself then leaves the brushes out.
    /// With other effects, and where nothing says which art shows, that walk counts them.
    fn brushes_beneath_effects(&mut self, n: &Node, areas: Option<&PrintAreas<'_>>) {
        let Some(areas) = areas else { return };
        let affected = n.appearance.effects.iter().any(|e| e.visible);
        let file = match &n.kind {
            NodeKind::PlacedDocument(p) if !affected && self.raster_depth.is_none() => Some(p),
            _ => None,
        };
        if self.unbrushed || self.region_only || !(self.own || self.placed) || !(affected || file.is_some()) {
            return;
        }
        // A file is read, and art made, only where it shows. Other objects are measured only with a brush in them.
        let brushed = || vectorcraft_render::can_hold_brush(&self.boxes.unmeasured(), n);
        let mut in_files = false;
        n.walk(&mut |c| in_files |= matches!(c.kind, NodeKind::PlacedDocument(_)));
        if (!in_files && !brushed()) || !self.written_bounds(n).is_some_and(|bounds| areas.meets(bounds)) || (in_files && !brushed()) {
            return;
        }
        if let Some(p) = file {
            if let Some(read) = self.d.mounted_placement(p)
                && let Some(placement) = p.art_xf(read.frame)
                && let Some(art) = self.d.placed_file_art(&p.key)
            {
                let own = std::mem::replace(&mut self.own, false);
                let placed = std::mem::replace(&mut self.placed, true);
                self.reshaped_brushes(n, &art, Some(&PrintAreas::Placed(placement, areas)), None);
                (self.own, self.placed) = (own, placed);
            }
            return;
        }
        // An image holds the art of the own strokes of `n` and leaves its members out.
        if vectorcraft_brush::has_brush(n) && self.drawn_as_image(n) != self.members_drawn_as_image(n) {
            return;
        }
        if let Some((object, reach)) = vectorcraft_render::beneath_effects(n, |object| self.painted_bounds(object)) {
            if reach.is_finite() {
                self.reshaped_brushes(n, &object, Some(&PrintAreas::Spread(reach, areas)), None);
            }
        } else if let Some(art) = self.kept_brushes(n) {
            self.reshaped_brushes(n, &art, Some(areas), Some(self.live_room.clone()));
        }
    }

    /// The art of group or layer `n` whose Vector Bevel or 3D effect keeps the brushes on strokes, or of
    /// path or compound path `n` with a Vector Bevel. `None` for a compound shape, and when the output
    /// writes hidden objects in `n`.
    fn kept_brushes(&self, n: &Node) -> Option<Node> {
        let keeps = match n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => !n.is_compound_shape(),
            NodeKind::Path { .. } | NodeKind::Compound { .. } => vectorcraft_render::effects::has_vector_bevel(n),
            _ => false,
        };
        if !keeps || self.with_written_art_visible(n).is_some() {
            return None;
        }
        let mut left = self.live_left.get();
        let art = vectorcraft_render::kept_brush_art(self.d, n, &mut left);
        self.live_left.set(left);
        art
    }

    /// Adds the art of the brushes in what live object or symbol instance `n` draws
    /// ([`Printed::live_brush_art`]), or a placed document that effects reshape. The walk of what `n` is
    /// made of then leaves its brushes out. So does that of the members of a compound shape, which draws
    /// their area in its own fills and strokes.
    fn live_brushes(&mut self, n: &Node, areas: Option<&PrintAreas<'_>>) {
        if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            self.unbrushed |= self.draws_area(n);
            return;
        }
        if let Some(art) = self.live_brush_art(n) {
            // The output keeps the art of a symbol apart from the objects of the document.
            let own = self.own;
            self.placed |= own;
            self.own &= !matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_));
            self.reshaped_brushes(n, &art, areas, Some(self.live_room.clone()));
            self.own = own;
        }
        // What `n` is made of lies elsewhere than `n` draws it.
        self.placed = false;
    }

    /// Whether the output draws the members of `n`, a compound shape with a stroke in it that can have a
    /// brush, as one area. It draws the members themselves when they are too many to combine.
    fn draws_area(&self, n: &Node) -> bool {
        use vectorcraft_render::effects;
        let outlined = |c: &Node| effects::outline_object(Some(self.d), c);
        n.is_compound_shape()
            && !(self.unbrushed || self.region_only)
            && vectorcraft_render::can_hold_brush(&self.boxes.unmeasured(), n)
            && effects::compound_shape_area(Some(self.d), n, Some(&outlined)).is_some()
    }

    /// The art that live object or symbol instance `n` draws, with the brushes on its strokes
    /// ([`vectorcraft_render::live_brush_art`]). `None` where the brushes don't count, where the walk
    /// is not in the place that the output draws `n` in, and when the output writes hidden objects in
    /// `n`.
    fn live_brush_art(&self, n: &Node) -> Option<Node> {
        if self.unbrushed || self.region_only || !(self.own || self.placed) || self.with_written_art_visible(n).is_some() {
            return None;
        }
        let mut left = self.live_left.get();
        let art = vectorcraft_render::live_brush_art(&self.boxes, n, &mut left);
        self.live_left.set(left);
        art
    }

    /// Adds the art of the brushes in `art`, the members of group or layer `n` as its effects leave them
    /// ([`Printed::reshaped_members`]), hidden ones that the output writes too, or what live object or
    /// symbol instance `n` draws. The walk of the members themselves then leaves their brushes out. That
    /// walk alone checks which type a page cuts off, so this one checks no pages for it and keeps the
    /// clipping paths and moves around `n`. `room` is the brush budget of the art when `n` is not in
    /// other such art.
    fn reshaped_brushes(&mut self, n: &Node, art: &Node, areas: Option<&PrintAreas<'_>>, room: Option<Rc<vectorcraft_render::BrushRoom>>) {
        let previous = (self.brushes_only.clone(), self.placed);
        self.placed |= self.own;
        let around = (std::mem::take(&mut self.pages), self.clips.len(), self.shift);
        let shared = previous.0.as_ref().and_then(|outer| outer.room.clone());
        let source_ids = previous.0.as_ref().map(|outer| outer.source_ids.clone()).unwrap_or_else(|| {
            let mut source_ids = HashSet::new();
            n.walk(&mut |source| {
                source_ids.insert(source.id);
            });
            Rc::new(source_ids)
        });
        self.brushes_only = Some(Rc::new(ReshapedBrushes { room: shared.or(room), source_ids }));
        self.node_contents(art, areas, true);
        self.clips.truncate(around.1);
        (self.pages, self.shift) = (around.0, around.2);
        (self.brushes_only, self.placed) = previous;
        self.unbrushed = true;
    }

    /// Whether the output writes `n` when it is hidden.
    fn writes_when_hidden(&self, n: &Node) -> bool {
        match self.hidden {
            HiddenArtwork::Omitted => false,
            // The layers of symbols, patterns and placed files are not layers of a PDF.
            HiddenArtwork::PdfLayers => self.own && matches!(n.kind, NodeKind::Layer { .. }),
            HiddenArtwork::Layers => matches!(n.kind, NodeKind::Layer { .. }),
            HiddenArtwork::Included => true,
        }
    }

    /// `n` with the hidden objects that the output writes made visible, `n` itself among them. `None` when
    /// it holds none. Only the branches that hold one are copied.
    /// When an operation replaces the members, its result leaves out hidden members.
    fn with_written_art_visible(&self, n: &Node) -> Option<Node> {
        if n.is_template() {
            return None;
        }
        let mut shown = (!n.visible && self.writes_when_hidden(n)).then(|| {
            let mut node = n.clone();
            node.visible = true;
            node
        });
        if !vectorcraft_render::effects::cuts_members(n)
            && let Some(children) = n.children()
        {
            for (index, child) in children.iter().enumerate() {
                if let Some(visible) = self.with_written_art_visible(child)
                    && let Some(slot) = shown.get_or_insert_with(|| n.clone()).children_mut().and_then(|c| c.get_mut(index))
                {
                    *slot = Arc::new(visible);
                }
            }
        }
        shown
    }

    fn rasterized_placement(&mut self, p: &vectorcraft_doc::PlacedDocument, depth: usize) {
        // The walk of the document's own objects takes the whole placed file, with its brushes.
        if self.brushes_only.is_some() {
            return;
        }
        use vectorcraft_render::placed_document::{ExactPlacedArt, exact_placed_art};

        let Some(blob) = self.d.images.get(&p.key) else {
            let preview = self.preview_key(&p.key);
            if let Some(out) = &mut self.fallbacks {
                out.placed_without_file.insert(preview);
            }
            return;
        };
        let (read, saved_preview) = match exact_placed_art(p, blob, depth) {
            Some(ExactPlacedArt::Document { read, saved_preview }) => (read, saved_preview),
            Some(ExactPlacedArt::Preview(_)) => return self.record_rasterized_placed_preview(&p.key, depth),
            // One too deep to be read and without a preview shows nothing.
            None if depth >= vectorcraft_doc::placed_document::MAX_DEPTH => return self.record_rasterized_placed_preview(&p.key, depth),
            None => return,
        };
        if p.art_xf(read.frame).is_none_or(|m| {
            let scale = m.determinant().abs().sqrt();
            !scale.is_finite() || scale <= 1e-12
        }) {
            return;
        }
        if saved_preview {
            return self.record_rasterized_placed_preview(&p.key, depth);
        }
        // Exact bitmap drawing enters the file with its own resources and prepared child reads.
        let _reads = read.doc.use_prepared_placed_reads();
        let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&read.doc.composite_fonts);
        let mut inner = Printed::new(&read.doc);
        // The copies that the clipping paths of the file make were counted with those around it.
        let fits = self.without_clip_copies().map(|fits| {
            let art = std::slice::from_ref(&read.art);
            WithoutClipCopies::new((fits.clips.layers(&read.doc, art), fits.clips))
        });
        inner.measured = fits.into();
        inner.paints_around = self.paints_around;
        inner.fallbacks = Some(PrintedFallbacks::default());
        inner.mask_only = true;
        inner.knockout = self.knockout;
        inner.raster_depth = Some(depth + 1);
        inner.placed_file = Some((self.output(), self.output_namespace(&p.key)));
        inner.node(&read.art, None);
        if let (Some(out), Some(inside)) = (&mut self.fallbacks, inner.fallbacks) {
            out.images.extend(inside.images);
            out.image_read_limit.extend(inside.image_read_limit);
            out.placed.extend(inside.placed);
            out.placed_read_limit.extend(inside.placed_read_limit);
            out.placed_without_file.extend(inside.placed_without_file);
        }
    }

    /// The art that placed document `p`, object `n`, shows. One that shows nothing, because it is past the
    /// limits of drawing and has no preview or because its file is not in the document, is recorded, and so
    /// is that a file is not mounted.
    fn placed_art(&mut self, n: &Node, p: &vectorcraft_doc::PlacedDocument) -> Vec<Node> {
        let art = p.art_in(n, Some(self.d));
        let left_out = art.is_empty() && self.d.placed_left_out(&p.key);
        let unmounted = !self.d.prepared_placement(&p.key);
        let without_file = art.is_empty() && unmounted && !self.d.images.contains_key(&p.key);
        let uninspected = unmounted && self.d.images.contains_key(&p.key);
        let preview = self.preview_key(&p.key);
        if self.painting
            && let Some(out) = &mut self.fallbacks
        {
            out.uninspected |= uninspected;
            if left_out {
                out.placed_left_out.insert(preview);
            } else if without_file {
                out.placed_without_file.insert(preview);
            }
        }
        art
    }

    fn record_rasterized_placed_preview(&mut self, key: &str, depth: usize) {
        let preview = self.preview_key(key);
        if let Some(out) = &mut self.fallbacks {
            if depth >= vectorcraft_doc::placed_document::MAX_DEPTH || self.d.placed_preview_hit_read_limit(key) {
                out.placed_read_limit.insert(preview);
            } else {
                out.placed.insert(preview);
            }
        }
    }

    /// The document whose placed files are mounted for output: that around the placed file being walked, or
    /// the one walked.
    fn output(&self) -> &'a Document {
        self.placed_file.as_ref().map_or(self.d, |(output, _)| *output)
    }

    /// The name in [`Self::output`] of resource `name` of the document walked.
    fn output_name(&self, name: &str) -> String {
        match &self.placed_file {
            Some((_, namespace)) if self.d.stores_image(name) => format!("{namespace}{name}"),
            Some((_, namespace)) => vectorcraft_doc::placed_document::name_within(namespace, name),
            None => name.to_owned(),
        }
    }

    /// What the names of the resources of the placed documents of `key` start with in [`Self::output`].
    fn output_namespace(&self, key: &str) -> String {
        self.output().placed_prefix(&self.output_name(key))
    }

    /// The key that the image of the saved preview of the placed documents of `key` has in [`Self::output`].
    fn preview_key(&self, key: &str) -> String {
        format!("{}preview", self.output_namespace(key))
    }

    /// Records for the preflight the images and placed documents that `step` of a blend shows, under
    /// the ids of the ones in the keys that it copies. A clipping path hides none of them: one that
    /// it hides in this step can show in the steps between.
    fn step_images(&mut self, step: &Node) {
        let (Some(report), Some(owner)) = (&mut self.preflight, self.owner) else { return };
        // A clipping path takes only their frames.
        if !step.visible || self.region_only || self.brushes_only.is_some() {
            return;
        }
        if matches!(step.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_)) {
            report.images.entry(step.id).or_insert(owner);
        }
        for c in step.children().into_iter().flatten() {
            self.step_images(c);
        }
    }

    fn image_colorized(n: &Node, blob: Option<&ImageBlob>) -> bool {
        matches!(n.extras().colorize.as_deref(), Some(Paint::Solid { .. })) && blob.is_none_or(ImageBlob::takes_colorize)
    }

    fn skips_image(&self, n: &Node, colorized: bool) -> bool {
        !self.in_effect && !n.is_distorted_image() && colorized && self.skip_overprints.is_some_and(|omits| omits(n))
    }

    fn record_image(&mut self, n: &Node, im: &ImageObject) {
        if self.brushes_only.is_some() {
            return;
        }
        let blob = self.d.image_blob(im);
        let colorized = Self::image_colorized(n, blob);
        let skipped = self.skips_image(n, colorized);
        if self.painting
            && im.link.is_none()
            && let Some(inputs) = &mut self.raster_inputs
        {
            inputs.insert(im.key.clone());
        }
        if self.painting
            && self.pixels == ImagePixels::All
            && let Some(images) = &mut self.images
        {
            if let Some(blob) = blob.filter(|_| !skipped) {
                let printed = images.entry(Arc::as_ptr(&blob.bytes) as usize).or_insert_with(|| PrintedImage {
                    blob: blob.clone(),
                    in_effect: false,
                    colorized: false,
                });
                printed.in_effect |= self.in_effect;
                printed.colorized |= colorized && !self.in_effect;
            } else if !skipped {
                self.missing_image = true;
                self.missing_in_effect |= self.in_effect;
            }
        }
        let key = self.output_name(&im.key);
        if self.painting
            && let Some(fallbacks) = &mut self.fallbacks
        {
            if self.d.placed_preview_hit_read_limit(&im.key) {
                fallbacks.placed_read_limit.insert(key);
            } else if self.d.is_placed_preview(&im.key) {
                fallbacks.placed.insert(key);
            } else if im.link.is_some() && self.d.image_blob(im).is_some_and(ImageBlob::is_proxy) {
                if self.d.image_preview_hit_read_limit(&im.key) {
                    fallbacks.image_read_limit.insert(key);
                } else {
                    fallbacks.images.insert(key);
                }
            }
        }
        if let (Some(p), Some(owner)) = (&mut self.preflight, self.owner) {
            p.images.entry(n.id).or_insert(owner);
        }
    }

    /// Adds the fonts of the art `n` draws besides its own shapes: its opacity mask, and the art of
    /// its paints and brushes and of those of its frame or path of type. `layout` is that of type `n`
    /// when it is at hand.
    fn drawn_art(
        &mut self,
        n: &Node,
        mask: Option<&Node>,
        (paint, frame): (&PaintArt<'_>, &PaintArt<'_>),
        layout: Option<&TextLayout>,
        areas: Option<&PrintAreas<'_>>,
        room: Option<(Option<&vectorcraft_render::BrushRoom>, bool)>,
    ) {
        if let Some(m) = mask {
            let overprints = self.skip_overprints.take();
            self.resource_art(m, true);
            self.skip_overprints = overprints;
        }
        let in_effect = self.in_effect;
        if !paint.is_empty() {
            // The fills and strokes of a group or layer can have raster effects that leave its members out.
            self.in_effect |= self.paint_drawn_as_image(n);
            self.paint_art(paint);
            self.in_effect = in_effect;
        }
        if !frame.is_empty() {
            // The frame or path of type has raster effects of its own.
            let around = Around { in_effect, skip_overprints: self.skip_overprints };
            let shape = n.type_path_shape();
            self.in_effect |= shape.as_ref().is_some_and(|shape| self.drawn_as_image(shape));
            self.paint_art(frame);
            if let Some(shape) = shape.filter(|_| frame.brushed) {
                // The type object's rows paint its characters. Its object effects also affect the path.
                let bare = paint.brushed.then(|| without_brush_art(n, false));
                self.brush_art(bare.as_ref().unwrap_or(n), &shape, layout, areas, around, room);
            }
            self.in_effect = in_effect;
        }
        if paint.brushed {
            self.in_effect |= self.paint_drawn_as_image(n);
            let bare = frame.brushed.then(|| without_brush_art(n, true));
            let n = bare.as_ref().unwrap_or(n);
            self.brush_art(n, n, layout, areas, self.around, room);
            self.in_effect = in_effect;
        }
    }

    /// Adds the art of the pieces that the brushes of `path` draw (art and pattern brushes leave type
    /// out): object `n` itself, or the type path of type `n`, with `around` what applies around it. The
    /// pieces are made where the output draws them, after geometry effects
    /// ([`vectorcraft_render::each_brushed_stroke`]). Only those that meet one of `areas` count. All of
    /// them count when the output can draw the stroke elsewhere: other effects draw its shadow or an
    /// image of it, and the random values of a brush follow the place of its path. The raster effects of
    /// the stroke itself draw around its pieces, so there only the clipping paths leave pieces out.
    /// `room`: `n` is in the art of a walk of the brushes alone ([`ReshapedBrushes`]), with the limit on
    /// copies that the objects in that art share, and whether the art lies where the output draws it.
    fn brush_art(
        &mut self,
        n: &Node,
        path: &Node,
        layout: Option<&TextLayout>,
        areas: Option<&PrintAreas<'_>>,
        around: Around<'a>,
        room: Option<(Option<&vectorcraft_render::BrushRoom>, bool)>,
    ) {
        use vectorcraft_render::{BrushPlace, effects};
        let object = &path.appearance.effects;
        // Whether effects make other art of the path, whose strokes don't carry all of theirs. Where that
        // art has a member for each image, the strokes without raster effects are drawn beside them.
        let beside_images = effects::placed_image_group(path).is_some();
        let other_art = beside_images || effects::has_transform_art(path);
        let in_place = self.own || room.is_some_and(|(_, placed)| placed);
        let areas = areas.filter(|a| in_place && !a.is_moved());
        // On plates, every image that a brush draws counts.
        let skips = around.skip_overprints.filter(|_| !self.separations && object_draws_art_as_is(path));
        // The raster effects of a fill or stroke draw it alone where the output draws each on its own. The
        // own fills and strokes of a group or layer are objects of their own beside its members.
        let split = matches!(path.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || super::rasterfx::splits_items(path);
        let apart = split && object.iter().all(|e| !e.visible || effects::is_geometry(&e.id));
        let (in_effect, overprints) = (self.in_effect, self.skip_overprints);
        let (brushes, d) = (self.brushes.clone(), self.d);
        let mut add = |stroke: &StrokeLayer, place: BrushPlace, pieces: Vec<Node>| {
            let apart = apart && (!other_art || beside_images && is_plain_stroke(path, stroke));
            self.in_effect = in_effect && (!apart || around.in_effect || !effects::raster_effects(&stroke.effects).is_empty());
            self.skip_overprints = skips.filter(|_| only_reshapes(&stroke.effects));
            let clip = areas.filter(|_| place == BrushPlace::Around).and_then(PrintAreas::clip);
            let shown = clip.map(|clip| self.shown_in_clip(clip, &pieces, (&stroke.effects, path.id)));
            let areas = areas.filter(|_| place == BrushPlace::OnPieces);
            for (index, piece) in pieces.iter().enumerate() {
                if shown.as_ref().is_none_or(|shown| shown.get(index) != Some(&false)) {
                    self.art(piece, areas);
                }
            }
        };
        match room.and_then(|(room, _)| room) {
            Some(room) => vectorcraft_render::each_brushed_stroke_in_art(&brushes, d, n, layout, room, &mut add),
            None => vectorcraft_render::each_brushed_stroke(&brushes, d, n, layout, &mut add),
        }
        self.in_effect = in_effect;
        self.skip_overprints = overprints;
    }

    /// Whether each of `pieces`, those of a brushed stroke, can show in the box `clip` once the raster
    /// effects of the stroke have drawn around it: its effects, in the object with that id. A piece
    /// without bounds counts as shown.
    fn shown_in_clip(&self, clip: Rect, pieces: &[Node], (list, id): (&[Effect], NodeId)) -> Vec<bool> {
        let bounds: Vec<Option<Rect>> = pieces.iter().map(|piece| self.painted_bounds(piece)).collect();
        let all = bounds.iter().flatten().copied().reduce(|a, b| a.union(b)).unwrap_or_default();
        let reach = vectorcraft_render::effects::outset(list, all, id.0);
        bounds.into_iter().map(|b| b.is_none_or(|b| meets_rect(clip, b.inflate(reach, reach)))).collect()
    }

    /// Adds the art of the patterns and symbols of `paint` that the walk hasn't been through yet.
    fn paint_art(&mut self, paint: &PaintArt<'_>) {
        let d = self.d;
        let pixels = self.pixels;
        if pixels == ImagePixels::InPatterns {
            self.pixels = ImagePixels::All;
        }
        let patterns = if self.omit_pattern_tiles && !self.in_effect { &[][..] } else { paint.patterns.as_slice() };
        for &name in patterns {
            if self.patterns.insert((name.to_string(), self.state()))
                && let Some(p) = d.pattern(name)
            {
                for art in &p.art {
                    self.resource_art(art, false);
                }
            }
        }
        // The symbols on the faces of 3D effects. The PDF writer omits none of their images.
        let overprints = self.skip_overprints.take();
        self.pixels = pixels.max(ImagePixels::InPatterns);
        for name in &paint.graphics {
            self.symbol(name);
        }
        self.pixels = pixels;
        self.skip_overprints = overprints;
    }

    /// Adds the fonts whose glyph outlines `n` clips to as a hidden clipping path: its own type,
    /// or the members of a group or layer that shape the region ([`Printed::each_region_member`]).
    /// [`Node::clip_shapes`] expands live objects before outlining them, so count their type
    /// conservatively without expanding them here.
    fn clip_fonts(&mut self, n: &Node) {
        if self.brushes_only.is_some() {
            return;
        }
        match &n.kind {
            NodeKind::Text(t) => self.text_fonts(t),
            NodeKind::Group { .. } | NodeKind::Layer { .. } => self.each_region_member(n, |walk, c, _| walk.clip_fonts(c)),
            // One walk also finds the template layers and zero-opacity art in it. A second one would
            // double the visits at each level of nested live objects.
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Mesh(_) | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
                self.in_region(|walk| walk.node_contents(n, None, true));
            }
            _ => {}
        }
    }

    /// Runs `walk` over the art of a live object that only shapes a clipping region.
    fn in_region(&mut self, walk: impl FnOnce(&mut Self)) {
        let own = std::mem::replace(&mut self.own, false);
        let pixels = std::mem::replace(&mut self.pixels, ImagePixels::None);
        let region_only = std::mem::replace(&mut self.region_only, true);
        walk(self);
        self.region_only = region_only;
        self.pixels = pixels;
        self.own = own;
    }

    /// Visits visible members that shape the region, excluding Shaper source art. Also visits a
    /// clip group's clipping path or a clipped Repeater's boundary at any visibility. Inside a
    /// Pathfinder operation, the count conservatively includes all visible art a clip group clips
    /// without measuring it against the clipping path. Trim, for example, uses only what the clip shows.
    /// `visit` also gets whether `n` is a clip group or clipping layer that clips the member, which
    /// [`Printed::node`] measures against the clipping path.
    fn each_region_member(&mut self, n: &Node, visit: fn(&mut Self, &Node, bool)) {
        let around = self.region_cut;
        self.region_cut |= vectorcraft_render::effects::cuts_members(n);
        let own_clip = n.clipping_path();
        let (members, clip) = match &n.kind {
            NodeKind::Group { children, clip: true } => (children.as_slice(), own_clip),
            NodeKind::Repeat(r) => match (&r.kind, r.boundary()) {
                (vectorcraft_doc::RepeatKind::Repeater(grid), Some(boundary)) if grid.clipped => (r.source.as_slice(), Some(boundary)),
                _ => (r.repeated(), None),
            },
            _ => {
                let members = n.children().map(Vec::as_slice).unwrap_or_default();
                // Outside an operation, a clipping layer shapes the region with its members alone.
                (members.get(usize::from(n.extras().shaper.is_some())..).unwrap_or_default(), own_clip.filter(|_| around))
            }
        };
        for c in members {
            let shapes = match clip {
                Some(clip) if Arc::ptr_eq(clip, c) => true,
                Some(_) => self.region_cut && c.visible,
                None => c.visible,
            };
            if shapes {
                visit(self, c, own_clip.is_some_and(|clip| !Arc::ptr_eq(clip, c)));
            }
        }
        self.region_cut = around;
    }

    /// Adds the fonts of the members of `n` that shape a clipping region.
    fn region_contents(&mut self, n: &Node) {
        self.each_region_member(n, |walk, c, _| if c.visible { walk.node(c, None) } else { walk.clip_fonts(c) });
    }

    /// Adds fonts from the art that shapes the clipping region of a visible live object and that
    /// [`Printed::node`] leaves out: template layers, zero-opacity art, and what a nested clip group
    /// or clipping layer clips.
    fn region_templates(&mut self, n: &Node) {
        self.each_region_member(n, Self::region_template);
        if let NodeKind::Blend { children, spec } = &n.kind {
            // The steps can show template layers that the keys hide.
            vectorcraft_doc::blend::blend_steps_from_hidden(children, spec, |step| self.region_template(&step, false));
        }
    }

    /// Adds all clipping fonts of `n` when it is `clipped`, a template layer or zero-opacity art, and
    /// those of such members otherwise.
    fn region_template(&mut self, n: &Node, clipped: bool) {
        if clipped || unpainted(n) {
            self.clip_fonts(n);
        } else {
            self.region_templates(n);
        }
    }

    /// Adds region-shaping fonts from the art in the visible clipping path `n` that [`Printed::node`]
    /// leaves out: template layers, zero-opacity art, and what a nested clip group in a Pathfinder
    /// operation or a nested clipping layer clips. `all` tracks whether an ancestor makes all of `n`
    /// such art. Checks each object as a whole against `areas`. `areas` does not apply inside a
    /// container whose effects move its members.
    fn template_clip_fonts(&mut self, n: &Node, all: bool, areas: Option<&PrintAreas<'_>>) {
        if self.brushes_only.is_some() {
            return;
        }
        let all = all || unpainted(n);
        let live = matches!(
            n.kind,
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Mesh(_) | NodeKind::Repeat(_) | NodeKind::Intertwine { .. }
        );
        // The effects of a container can move its members. Its fills, strokes and painted effects, such as a
        // shadow, don't change the region.
        let container = live || matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        let moves = |e: &vectorcraft_doc::Effect| {
            use vectorcraft_render::effects::{is_pathfinder, is_raster};
            e.visible && !is_pathfinder(&e.id) && !is_raster(&e.id)
        };
        let areas = areas.filter(|_| !container || !n.appearance.effects.iter().any(moves));
        match &n.kind {
            NodeKind::Group { children, clip: true } => {
                // An operation around it takes what it clips too.
                let cut = self.region_cut;
                for c in children {
                    let clips = n.clips_by(c);
                    if (all && clips) || (cut && c.visible) {
                        self.template_clip_fonts(c, all || !clips, areas);
                    }
                }
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                let around = self.region_cut;
                self.region_cut |= vectorcraft_render::effects::cuts_members(n);
                let clip = n.clipping_path();
                for c in children.iter().skip(usize::from(n.extras().shaper.is_some())) {
                    let clips = clip.is_some_and(|clip| Arc::ptr_eq(clip, c));
                    if c.visible || (around && clips) {
                        // A clipping layer shapes the region with all of what it clips.
                        let left_out = if clips { !c.visible } else { clip.is_some() };
                        self.template_clip_fonts(c, all || left_out, areas);
                    }
                }
                self.region_cut = around;
            }
            // The effects of its fills and strokes can move what type paints, but not the region.
            _ if (all || live) && areas.is_none_or(|a| self.meets(n, a) || n.geometric_bounds().is_some_and(|b| a.meets(b))) => {
                if all {
                    self.clip_fonts(n);
                } else {
                    self.in_region(|walk| walk.region_templates(n));
                }
            }
            _ => {}
        }
    }

    /// Adds fonts used to outline drawn runs for clipping, excluding fonts carried by their file.
    fn text_fonts(&mut self, t: &TextObject) {
        if self.mask_only {
            return;
        }
        self.add_drawn_fonts(t, &laid_out_runs(t, vectorcraft_text::FontDb::global().has_composite_ruby(t)));
    }

    /// Adds the fonts of the `drawn` runs of `t`, attributed to the object that draws them.
    fn add_drawn_fonts(&mut self, t: &TextObject, drawn: &DrawnRuns<'_>) {
        let fonts = drawn.fonts(t);
        if let (Some(p), Some(owner)) = (&mut self.preflight, self.owner) {
            for font in &fonts {
                p.fonts.entry(font.clone()).or_default().insert(owner);
            }
        }
        self.fonts.extend(fonts);
    }

    /// Adds the fonts of symbol `name`'s art, the first time it is shown.
    fn symbol(&mut self, name: &str) {
        if self.symbols.insert((name.to_string(), self.state()))
            && let Some(s) = self.boxes.symbol(name)
        {
            self.resource_art(&s.art, true);
        }
    }

    /// Walks generated `art` within `areas`, keeping findings attributed to the object that draws it.
    fn art(&mut self, art: &Node, areas: Option<&PrintAreas<'_>>) {
        let own = std::mem::replace(&mut self.own, false);
        self.node(art, areas);
        self.own = own;
    }

    /// The bounds of the outline that clips the own fills and strokes of `n` after the effects of the
    /// clipping path and the geometry and Pathfinder effects of `n`, whose members are then `reshaped`
    /// ([`Printed::reshaped_members`]). The effects of those fills and strokes do not move it. Copies of the
    /// path that do not fit in the output are left out ([`Printed::measured_clip`]). With no outline
    /// bounds, the caller keeps the existing page query.
    fn own_paint_clip(&self, n: &Node, reshaped: Option<&Node>) -> Option<Rect> {
        use vectorcraft_render::effects;
        let shown = match reshaped {
            Some(art) => art,
            None if effects::has_geometry(&n.appearance.effects) || effects::has_pathfinder(n) => return None,
            None => n,
        };
        // The reshaped members have lost the fills and strokes of `n`, which tell whether the path is painted.
        effects::preview::clip_region_box(&self.measured_clip(n, shown.clipping_path()?))
    }

    /// Where `n` paints, its effects applied as far as the output applies them
    /// ([`vectorcraft_render::painted_bounds_within_limit`]).
    fn painted_bounds(&self, n: &Node) -> Option<Rect> {
        self.bounds_painted_in(self.paints_around, n)
    }

    /// `areas` for the members of group or layer `n`, whose raster effects draw it as a whole, while the
    /// images are collected: a member that reaches none of them even spread by those effects is not seen
    /// there. `None` when all the members count: for a clip group, in a knockout group, for Print when `n`
    /// has fills or strokes of its own (`own_paint`), and without a [`Self::raster_reach`].
    fn spread_areas<'b>(&self, n: &Node, own_paint: bool, areas: Option<&'b PrintAreas<'b>>) -> Option<PrintAreas<'b>> {
        if self.images.is_none() || n.clips() || self.knockout || own_paint && self.makes_image.is_none() {
            return None;
        }
        Some(PrintAreas::Spread(self.raster_reach(n)?, areas?))
    }

    /// How far to each side of a member the effects of group or layer `n` draw what the member paints.
    /// `None` when one of them can draw it anywhere, as a filter over the pixels of the whole object does,
    /// and when `n` has a visible effect that is not a raster effect.
    fn raster_reach(&self, n: &Node) -> Option<f64> {
        use vectorcraft_render::effects::{PixelGrid, RasterFx, raster_effects_of};

        let effects = raster_effects_of(&n.appearance.effects, n.id.0);
        let shown = n.appearance.effects.iter().filter(|e| e.visible).count();
        if effects.len() != shown || effects.iter().any(|fx| matches!(fx, RasterFx::Pixel(_))) {
            return None;
        }
        // Each effect draws what the ones before it made, in pixels that a large object and a Rasterize make
        // wider, and a pixel shows the art across it.
        let bounds = self.painted_bounds(n)?;
        let line = 72.0 / self.d.raster_ppi();
        let grid = PixelGrid { px: vectorcraft_render::effect_pixel(bounds, line), line }.before(&effects);
        let reach = effects.iter().map(|fx| fx.reads_on(bounds, grid) + 2.0 * grid.px).sum::<f64>();
        reach.is_finite().then_some(reach)
    }

    /// The bounds of what `n` paints in the output, with the hidden objects that the output writes. The
    /// effects of a layer measure it without its hidden members, so the bounds with and without them
    /// are united.
    fn written_bounds(&self, n: &Node) -> Option<Rect> {
        let bounds = self.painted_bounds(n);
        if self.hidden != HiddenArtwork::Omitted
            && let Some(shown) = self.with_written_art_visible(n)
        {
            return craft_geom::union_opt(bounds, self.painted_bounds(&shown));
        }
        bounds
    }

    /// Nothing in art that paints wholly inside or outside each page (its painted `bounds`) is cut
    /// by a page's edge: the walk below it checks no pages. Below a container that draws its art
    /// elsewhere ([`Printed::drawn`]) the bounds are where the art lies, so they say nothing.
    fn leave_pages_not_crossed_by(&mut self, bounds: Option<Rect>) {
        if self.own && self.drawn.is_none() && bounds.is_some_and(|b| !self.crosses_a_page(b + self.shift)) {
            self.pages = &[];
        }
    }

    /// Notes type `n` as cut off when its glyphs run over a page's edge.
    fn note_cut_type(&mut self, n: &Node) {
        if self.own && !self.mask_only && self.runs_over_a_page(n) {
            self.cut.insert(n.id);
        }
    }

    /// Inside `n` whose opacity mask clips (Clip on): what the mask's art doesn't cover is hidden.
    /// The mask stays where it is when the effects of `n` move its art.
    fn enter_mask(&mut self, n: &Node) {
        if self.own && self.drawn.is_none() && !self.pages.is_empty() {
            self.clips.extend(self.mask_clip(n, self.shift));
        }
    }

    /// The clip of the opacity mask of `n`, moved by `shift`, when it clips: the box its art paints.
    fn mask_clip(&self, n: &Node, shift: Vec2) -> Option<Clip> {
        let m = n.extras().mask.as_deref().filter(|m| !m.disabled && m.clip)?;
        // No group or layer around `n` paints the shapes in its mask.
        let b = self.bounds_painted_in(false, &m.art);
        Some(Clip::new(ClipShape::Rect(b), shift))
    }

    /// Inside group or layer `n` whose own effects (`moved`, [`vectorcraft_render::effects::has_container_appearance`])
    /// do more than move it by `offset` (scale, turn, warp…): the type below it is measured in the
    /// art `n` draws ([`vectorcraft_render::effects::evaluate_container`]), unless a container
    /// around it already draws it. A container whose effects leave its members where they are (a
    /// drop shadow) gives no art. A container with a 3D effect is not evaluated here: its solids are
    /// built for each type in it ([`Printed::find_drawn`]). All containers use the art and resources
    /// used for measurement ([`Self::measured_art`]).
    fn enter_drawn(&mut self, n: &Node, moved: bool, offset: Option<Vec2>) {
        if !moved || offset.is_some() || !self.own || self.pages.is_empty() || self.drawn.is_some() {
            return;
        }
        let (changed, doc) = self.measured_art(n);
        if has_three_d(n) {
            let art = changed.unwrap_or_else(|| n.clone());
            self.drawn = Some(std::rc::Rc::new(Drawn { art, shift: self.shift, raw: true }));
        } else if let Some(art) = vectorcraft_render::effects::evaluate_container(Some(doc), changed.as_ref().unwrap_or(n)) {
            self.drawn = Some(std::rc::Rc::new(Drawn { art, shift: self.shift, raw: false }));
        }
    }

    /// Inside `n`, when it is a blend, envelope or Repeat, which draws its art elsewhere than it
    /// lies: the type below it is measured in the art it draws
    /// ([`vectorcraft_render::effects::expand_live_for_drawing`]), where that art keeps the type's
    /// id; type it doesn't find there isn't measured. Uses the art and resources used for measurement.
    fn enter_live(&mut self, n: &Node) {
        let live = matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_));
        if !live || !self.own || self.pages.is_empty() || self.drawn.is_some() {
            return;
        }
        let (changed, doc) = self.measured_art(n);
        let art = vectorcraft_render::effects::expand_live_for_drawing(Some(doc), changed.as_ref().unwrap_or(n));
        let art = Node::group(n.id, art.into_iter().map(Arc::new).collect());
        self.drawn = Some(std::rc::Rc::new(Drawn { art, shift: self.shift, raw: false }));
    }

    /// Inside group or layer `n` moved by `offset` (its own effects), whose clipping path clips the
    /// rest when `clip`: its art is drawn moved, and cut by that clipping path. A compound shape or
    /// a group with a Pathfinder effect draws the area its members make ([`ClipShape::Cut`]). Below
    /// a container that draws its art elsewhere, its art holds the moves and clipping paths.
    fn enter_container(&mut self, n: &Node, offset: Option<Vec2>, children: &[Arc<Node>], clip: bool) {
        if self.own && self.drawn.is_none() {
            self.shift += offset.unwrap_or(Vec2::ZERO);
            let path = vectorcraft_doc::clipping_path_in(children).filter(|_| clip).and_then(|i| children.get(i));
            let clip = path.map(|path| Clip::new(ClipShape::Path(self.measured_clip(n, path)), self.shift));
            self.clips.extend(clip);
            if cuts_members(n) {
                let changed = self.measured_art(n).0;
                self.clips.extend(cut_area(changed.as_ref().unwrap_or(n), self.shift));
            }
        }
    }

    /// Whether box `b`, where it is drawn, meets one of the pages without lying inside it: that
    /// page cuts it off (also when another page holds it).
    fn crosses_a_page(&self, b: Rect) -> bool {
        self.pages.iter().any(|p| cut_by(*p, &[b]))
    }

    /// Whether the glyphs of type `n` that show inside the clipping paths around it run over the
    /// edge of one of the pages: its outlines with its own geometry and 3D effects applied, as the
    /// renderer draws them, each run's path with the strokes of that run, without its painted
    /// frame and the paths that paint nothing. Below a container that draws its art elsewhere, its
    /// outlines where that art has them.
    fn runs_over_a_page(&self, n: &Node) -> bool {
        if self.pages.is_empty() {
            return false;
        }
        // In a compound shape or a Pathfinder result the area paints the glyphs, not their runs.
        let in_cut = self.clips.iter().any(|c| c.cut);
        let framed = has_painted_frame(n);
        let mut found = Vec::new();
        match &self.drawn {
            Some(drawn) => {
                let look = Look { id: n.id, framed, in_cut, shift: drawn.shift };
                self.find_drawn(&drawn.art, &look, drawn.raw, true, &mut Vec::new(), &mut found);
            }
            None => {
                // What type paints holds its glyphs: no outlines are built for type that paints
                // wholly inside or outside each page.
                let bounds = self.painted_bounds(n).or_else(|| n.geometric_bounds().filter(|_| in_cut));
                if !bounds.is_some_and(|b| self.crosses_a_page(b + self.shift)) {
                    return false;
                }
                let Some(art) = type_art(self.measured_doc(), n) else { return false };
                found.push((glyph_pieces(&art, framed, in_cut, self.shift), Vec::new()));
            }
        }
        #[cfg(test)]
        EDGE_OUTLINES.with(|count| count.set(count.get() + 1));
        let all = found.iter().flat_map(|(pieces, _)| pieces).map(|p| p.bounds).reduce(|a, b| a.union(b));
        // Type wholly inside or outside each page isn't cut, whatever clips it.
        if !all.is_some_and(|b| self.crosses_a_page(b)) {
            return false;
        }
        let lists: Vec<Vec<&Clip>> = found.iter().map(|(_, inner)| self.clips.iter().chain(inner).collect()).collect();
        let pieces: Vec<(&Piece, &[&Clip])> =
            found.iter().zip(&lists).flat_map(|((pieces, _), clips)| pieces.iter().map(move |p| (p, clips.as_slice()))).collect();
        let bounds: Vec<Rect> = pieces.iter().map(|(p, _)| p.bounds).collect();
        // What the clipping paths show of each piece, cut out once, for the first page that asks.
        let cuts: Vec<std::cell::OnceCell<Option<Rect>>> = pieces.iter().map(|_| std::cell::OnceCell::new()).collect();
        let doc = self.measured_doc();
        let shown = |i: usize| {
            let (piece, clips) = pieces[i];
            *cuts[i].get_or_init(|| clips.iter().try_fold(piece.bounds, |b, c| c.shown(doc, b, piece.contour.as_ref())))
        };
        self.pages.iter().any(|p| shown_cut_by(*p, &bounds, &shown))
    }

    /// The glyphs of type `look.id` in `art`, the art a container draws: for each place `art` draws
    /// them, their pieces ([`glyph_pieces`]) with the clipping paths around them there (`clips`,
    /// those of the containers walked into and the opacity masks that clip). The containers in
    /// `art` are taken as they draw, as [`Printed::enter_drawn`] and [`Printed::enter_live`] take
    /// them (`evaluate`; `art` itself, `top`, is already drawn unless it was kept as it is): a
    /// container with a 3D effect as the solids it builds of the type, a compound shape or
    /// Pathfinder effect by the area it draws, a group or layer with effects of its own as the art
    /// it draws, a blend, envelope or Repeat as its art.
    fn find_drawn(&self, art: &Node, look: &Look, evaluate: bool, top: bool, clips: &mut Vec<Clip>, found: &mut Vec<(Vec<Piece>, Vec<Clip>)>) {
        if !art.visible || !holds(art, look.id) {
            return;
        }
        use vectorcraft_render::effects as fx;
        let doc = self.measured_doc();
        let depth = clips.len();
        let shift = look.shift;
        if !top {
            clips.extend(self.mask_clip(art, shift));
        }
        let in_cut = look.in_cut || clips.iter().any(|c| c.cut);
        if art.id == look.id {
            found.extend(type_art(doc, art).map(|o| (glyph_pieces(&o, look.framed, in_cut, shift), clips.clone())));
        } else if let Some(solids) = (evaluate && has_three_d(art)).then(|| three_d_art(doc, &self.only_painting(art, look.id))).flatten() {
            // Only the type paints in it: the solids it builds are the type's.
            found.push((glyph_pieces(&solids, false, in_cut, shift), clips.clone()));
        } else if evaluate && cuts_members(art) && art.appearance.effects.iter().all(|e| !e.visible || fx::is_pathfinder(&e.id)) {
            clips.extend(cut_area(art, shift));
            self.find_in_members(art, look, clips, found);
        } else if let Some(drawn) = (evaluate && fx::has_container_appearance(art)).then(|| fx::evaluate_container(Some(doc), art)).flatten() {
            self.find_in_members(&drawn, look, clips, found);
        } else if evaluate && matches!(art.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_)) {
            for a in fx::expand_live_for_drawing(Some(doc), art) {
                self.find_drawn(&a, look, true, false, clips, found);
            }
        } else {
            self.find_in_members(art, look, clips, found);
        }
        clips.truncate(depth);
    }

    /// [`Printed::find_drawn`] in the members of group or layer `art`, inside its clipping path.
    fn find_in_members(&self, art: &Node, look: &Look, clips: &mut Vec<Clip>, found: &mut Vec<(Vec<Piece>, Vec<Clip>)>) {
        if let NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } = &art.kind {
            let depth = clips.len();
            let path = vectorcraft_doc::clipping_path_in(children).filter(|_| *clip).and_then(|i| children.get(i));
            // The art came from `measured_art`, so its clipping paths have lost the copies that do not fit.
            clips.extend(path.map(|path| Clip::new(ClipShape::Path(path.clone()), look.shift)));
            for c in children {
                self.find_drawn(c, look, true, false, clips, found);
            }
            clips.truncate(depth);
        }
    }

    /// Group or layer `n` with only type `id` in it painting: every other object keeps its shape,
    /// so the solids of `n`'s 3D effect turn about the axis they turn about in the document, but
    /// paints nothing, and builds no solid or an unpainted one. Symbol instances, blends,
    /// envelopes and Repeats are taken as their art.
    fn only_painting(&self, n: &Node, id: NodeId) -> Node {
        let mut out = n.clone();
        for c in out.children_mut().into_iter().flatten() {
            if c.id != id {
                *c = Arc::new(self.unpainted(c, id));
            }
        }
        out
    }

    /// `n` painting nothing, but type `id` in it ([`Printed::only_painting`]).
    fn unpainted(&self, n: &Node, id: NodeId) -> Node {
        use vectorcraft_render::effects as fx;
        let mut n = match &n.kind {
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => {
                let mut g = Node::group(n.id, fx::expand_live_for_drawing(Some(self.measured_doc()), n).into_iter().map(Arc::new).collect());
                g.visible = n.visible;
                g
            }
            NodeKind::SymbolInstance { symbol, .. } => {
                let (doc, shown) = match self.without_clip_copies() {
                    Some(fits) => (&fits.d, fits.d.symbol_boxes_by(&fits.symbols).symbol(symbol)),
                    None => (self.d, self.boxes.symbol(symbol)),
                };
                shown.and_then(|s| fx::instance_as_art(Some(doc), n, Some(&s.art))).unwrap_or_else(|| n.clone())
            }
            _ => n.clone(),
        };
        n.appearance.items.clear();
        match &mut n.kind {
            NodeKind::Text(t) => {
                for r in &mut t.runs {
                    (r.style.fill, r.style.stroke) = (Paint::None, Paint::None);
                }
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } => n = self.only_painting(&n, id),
            _ => {}
        }
        n
    }

    /// `clip`, the clipping path of `holder`, without its copies when those of the document do not fit
    /// ([`Self::without_clip_copies`]). A painted path keeps those that print ([`MeasuredClips`]).
    fn measured_clip(&self, holder: &Node, clip: &Arc<Node>) -> Arc<Node> {
        let painted = self.paints_around || holder.appearance.items.iter().any(vectorcraft_render::effects::draws);
        let measured = self.without_clip_copies().and_then(|fits| fits.clips.clip(painted, clip));
        measured.map_or_else(|| clip.clone(), Arc::new)
    }

    /// The document to measure objects in when the copies that its clipping paths make do not fit in the
    /// limit of the output ([`vectorcraft_render::effects::measured_layers_without_clip_copies`]).
    /// Counts the layers given to the walk, with the hidden objects that it enters, and uses the resources
    /// of the whole document.
    fn without_clip_copies(&self) -> Option<&WithoutClipCopies> {
        use vectorcraft_render::effects::{HiddenClips, measured_layers_without_clip_copies};

        let measured = || {
            let hidden = match self.hidden {
                HiddenArtwork::Omitted => HiddenClips::LeftOut,
                HiddenArtwork::PdfLayers | HiddenArtwork::Layers => HiddenClips::InLayers,
                HiddenArtwork::Included => HiddenClips::Counted,
            };
            measured_layers_without_clip_copies(self.d, self.layers, hidden).map(WithoutClipCopies::new)
        };
        self.measured.get_or_init(measured).as_ref()
    }

    /// The art and resources to evaluate after omitting over-limit clipping path copies.
    fn measured_art(&self, n: &Node) -> (Option<Node>, &Document) {
        let changed = self.without_clip_copies().and_then(|fits| fits.clips.art(self.paints_around, n));
        (changed, self.measured_doc())
    }

    /// The document whose symbols, patterns and placed files the art of [`Self::measured_art`] draws.
    fn measured_doc(&self) -> &Document {
        self.without_clip_copies().map_or(self.d, |fits| &fits.d)
    }

    /// [`Self::painted_bounds`] of `n`. `painted`: whether a group or layer around it paints its shape.
    fn bounds_painted_in(&self, painted: bool, n: &Node) -> Option<Rect> {
        use vectorcraft_render::painted_bounds_within_limit;

        #[cfg(test)]
        MEASURED.with(|count| count.set(count.get() + 1));
        let Some(fits) = self.without_clip_copies() else { return painted_bounds_within_limit(&self.boxes.unmeasured(), n) };
        let changed = fits.clips.art(painted, n);
        painted_bounds_within_limit(&fits.d.symbol_boxes_by(&fits.symbols), changed.as_ref().unwrap_or(n))
    }

    /// Whether `n` and its drop shadows, each on the side it is offset to, all miss `areas`.
    /// [`Self::painted_bounds`] leaves the room for a shadow on every side. False for an object with
    /// effects of its own other than drop shadows, with brushed strokes, with a frame or path of type,
    /// or with hidden art that the output writes.
    fn shadows_miss(&self, n: &Node, areas: &PrintAreas<'_>) -> bool {
        use vectorcraft_render::effects::{RasterFx, raster_effects_of};

        let mut shown = n.appearance.effects.iter().filter(|e| e.visible).peekable();
        if shown.peek().is_none() || !shown.all(|e| e.id == "stylize.dropShadow") || n.type_path_shape().is_some() {
            return false;
        }
        let symbols = self.boxes.unmeasured();
        if vectorcraft_brush::reach_within(&symbols, n) > 0.0 {
            return false;
        }
        if self.hidden != HiddenArtwork::Omitted && self.with_written_art_visible(n).is_some() {
            return false;
        }
        if vectorcraft_render::effects::draws_live_brush_art(&symbols, &Default::default(), n) {
            return false;
        }
        // These boxes hold all the brush art of the symbols that `n` shows, which has no live effects.
        let brushed = self.boxes.unmeasured().with_brush_art(vectorcraft_brush::instance_reach);
        let visual = n.visual_bounds_with(&brushed);
        if visual.is_some_and(|b| areas.meets(b)) {
            return false;
        }
        let source = vectorcraft_render::bounds_within_limit(&symbols, n, vectorcraft_render::effect_source_bounds);
        let Some(source) = craft_geom::union_opt(source, visual) else { return false };
        let line = 72.0 / self.d.raster_ppi();
        let mut painted = source;
        for fx in raster_effects_of(&n.appearance.effects, n.id.0) {
            let RasterFx::DropShadow { dx, dy, blur, .. } = fx else { return false };
            // A blur also reads the pixel next to the ones it reaches. The shadows before this one cast it too.
            let reach = if blur > 0.0 { 1.5 * blur + line } else { 0.0 };
            painted = painted.union((painted + Vec2::new(dx, dy)).inflate(reach, reach));
        }
        painted.is_finite() && !areas.meets(painted)
    }

    /// Whether what `n` paints, its effects applied, meets one of `areas`.
    fn meets(&self, n: &Node, areas: &PrintAreas<'_>) -> bool {
        self.written_bounds(n).is_some_and(|b| areas.meets(b))
    }
}

/// Whether `drawn`, a stroke in the art that effects make of `n`, is one of `n` without raster effects.
/// That art can hold a stroke with raster effects without them, so `drawn` is not when it also matches
/// such a stroke of `n` but for the effects.
fn is_plain_stroke(n: &Node, drawn: &StrokeLayer) -> bool {
    let bare = |s: &StrokeLayer| StrokeLayer { effects: vec![], ..s.clone() };
    let shown = bare(drawn);
    let mut found = false;
    for item in &n.appearance.items {
        if let AppearanceItem::Stroke(s) = item
            && paints(item)
            && bare(s) == shown
        {
            if !vectorcraft_render::effects::raster_effects(&s.effects).is_empty() {
                return false;
            }
            found = true;
        }
    }
    found
}

#[cfg(test)]
thread_local! {
    /// The objects that [`Printed::bounds_painted_in`] measured on this thread.
    pub(crate) static MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The type objects whose outlines [`Printed::runs_over_a_page`] built on this thread.
    pub(crate) static EDGE_OUTLINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The clipping outlines [`Clip::outline`] made on this thread, and the boxes [`Clip::shown`]
    /// cut to them.
    pub(crate) static CLIP_OUTLINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static CLIP_CUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A group or layer whose own effects draw its members elsewhere than they lie, or a live object,
/// as it draws them ([`Printed::enter_drawn`], [`Printed::enter_live`]: type outlined, with its
/// id), and how far the effects of the containers around it move it. A container with a 3D effect
/// is kept as it is (`raw`): [`Printed::find_drawn`] builds its solids for each type in it.
struct Drawn {
    art: Node,
    shift: Vec2,
    raw: bool,
}

/// What [`Printed::find_drawn`] looks for: type `id`, whose outlines hold its painted frame when
/// `framed`, in a compound shape or Pathfinder result when `in_cut`, in art moved by `shift`.
struct Look {
    id: NodeId,
    framed: bool,
    in_cut: bool,
    shift: Vec2,
}

/// Edges that touch a page's edge aren't cut by it.
const EDGE_SLACK: f64 = 0.01;

/// Whether box `b` meets page `p`.
fn meets_page(p: Rect, b: Rect) -> bool {
    b.intersect(p).area() > 0.0
}

/// Whether box `b` lies inside page `p`.
fn inside_page(p: Rect, b: Rect) -> bool {
    p.inflate(EDGE_SLACK, EDGE_SLACK).contains_rect(b)
}

/// Whether page `p` cuts off art drawn in `boxes`: one of them meets it, and it doesn't hold them
/// all.
fn cut_by(p: Rect, boxes: &[Rect]) -> bool {
    boxes.iter().any(|b| meets_page(p, *b)) && boxes.iter().any(|b| !inside_page(p, *b))
}

/// [`cut_by`] for what the clipping paths around the boxes of `pieces` show of them (`shown`, by index): one
/// shown box meets page `p`, and one isn't inside it. What is shown of a piece lies in the piece,
/// so a piece inside the page can only meet it, and one outside it only lie outside it: their
/// clipping paths are only cut with when the pieces across the page's edge leave that open.
fn shown_cut_by(p: Rect, pieces: &[Rect], shown: &impl Fn(usize) -> Option<Rect>) -> bool {
    let (mut meets, mut out) = (false, false);
    for (i, b) in pieces.iter().enumerate() {
        if meets_page(p, *b)
            && !inside_page(p, *b)
            && let Some(s) = shown(i)
        {
            meets |= meets_page(p, s);
            out |= !inside_page(p, s);
            if meets && out {
                return true;
            }
        }
    }
    meets = meets || pieces.iter().enumerate().any(|(i, b)| meets_page(p, *b) && inside_page(p, *b) && shown(i).is_some_and(|s| meets_page(p, s)));
    meets && (out || pieces.iter().enumerate().any(|(i, b)| !meets_page(p, *b) && shown(i).is_some_and(|s| !inside_page(p, s))))
}

/// Whether `n` carries a 3D effect: a Revolve, or an Extrude & Bevel, Inflate or Rotate.
fn has_three_d(n: &Node) -> bool {
    vectorcraft_render::effects::has_revolve(n) || vectorcraft_render::effects::has_solid(n)
}

/// The art the 3D effect of `n` draws, its shaded faces ([`vectorcraft_render::effects::solid_art_in`],
/// [`vectorcraft_render::effects::revolve_art_in`]) reshaped by the geometry effects after it.
/// `None` without a 3D effect, or when it builds nothing (it is drawn as without it).
fn three_d_art(d: &Document, n: &Node) -> Option<Node> {
    use vectorcraft_render::effects as fx;
    if !has_three_d(n) {
        return None;
    }
    let art = fx::revolve_art_in(Some(d), n).or_else(|| fx::solid_art_in(Some(d), n))?;
    Some(fx::evaluate_container(Some(d), &art).unwrap_or(art))
}

/// Type `n` as the renderer draws it: as the solids of its 3D effect, else with its own geometry
/// effects applied, else outlined. Type a container drew already (its outlines) as it is.
fn type_art(d: &Document, n: &Node) -> Option<Node> {
    three_d_art(d, n).or_else(|| match n.kind {
        NodeKind::Text(_) => vectorcraft_render::effects::reshape(Some(d), n, None).or_else(|| vectorcraft_render::effects::outline_text(n)),
        _ => Some(n.clone()),
    })
}

/// Whether `n` is the object `id` or holds it.
fn holds(n: &Node, id: NodeId) -> bool {
    n.id == id || n.children().is_some_and(|c| c.iter().any(|c| holds(c, id)))
}

/// Whether `n` draws the area its members make instead of its members: a compound shape, or a
/// group or layer with a Pathfinder effect that replaces them.
fn cuts_members(n: &Node) -> bool {
    vectorcraft_render::effects::cuts_members(n)
}

/// The area `n` draws instead of its members ([`cuts_members`]), moved by `shift`, as a clip of
/// the type in it.
fn cut_area(n: &Node, shift: Vec2) -> Option<Clip> {
    cuts_members(n).then(|| Clip::new(ClipShape::Cut(n.clone()), shift))
}

/// Returns whether `n` is a template layer or has zero opacity.
fn unpainted(n: &Node) -> bool {
    n.is_template() || n.opacity <= 0.0
}

/// Whether fill or stroke `i` paints something: it has a paint ([`vectorcraft_render::effects::paints`])
/// that isn't fully transparent.
fn draws(i: &AppearanceItem) -> bool {
    vectorcraft_render::effects::paints(i) && i.opacity() > 0.0
}

/// The areas that `n` ([`cuts_members`]) paints: a compound shape's area when it is painted, or the
/// painted objects of its Pathfinder effect's result. `None` when the effect is past its budget
/// and leaves the members as they are.
fn cut_parts(d: &Document, n: &Node) -> Option<Vec<(PathData, FillRule)>> {
    use vectorcraft_render::effects as fx;
    let hook = |c: &Node| fx::outline_object(Some(d), c);
    let own = n.appearance.items.iter().any(draws);
    if n.is_compound_shape() {
        if !own {
            return Some(Vec::new());
        }
        return fx::compound_shape_area(Some(d), n, Some(&hook)).map(|area| vec![(area, FillRule::NonZero)]);
    }
    let results = fx::pathfinder_children(Some(d), n, Some(&hook))?;
    let members = n.children()?;
    if results.iter().any(|r| members.iter().any(|m| Arc::ptr_eq(r, m))) {
        return None;
    }
    Some(results.iter().filter(|r| r.visible && (own || r.appearance.items.iter().any(draws))).filter_map(|r| super::pathops::node_path(r)).collect())
}

/// Whether the outlines of type `n` hold its painted frame (area type's frame, type on a path's
/// path): the first piece of the group of its outlines, as [`vectorcraft_render::effects::outline_text`]
/// adds it.
fn has_painted_frame(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if n.extras().perspective.is_none()
        && t.type_path_outline().is_some()
        && t.type_path_appearance().is_some_and(|ap| ap.items.iter().any(vectorcraft_render::effects::paints)))
}

/// A glyph's contour where it is drawn: the box it paints. In a compound shape or Pathfinder
/// result, whose area draws its shape, a run's whole path instead, with that path itself: one of
/// its contours alone would fill the counter of an "o".
struct Piece {
    bounds: Rect,
    contour: Option<(PathData, FillRule)>,
}

/// The pieces that the glyphs in `art` (type's outlines, [`type_art`]) paint, moved by `shift`: one
/// for each subpath of each path (each glyph's contour) with what the path's strokes paint round
/// it, their miter spikes included, and with `in_cut` one for each path with the path itself
/// ([`Piece`]). A path that paints nothing (the
/// invisible text of a scanned PDF) is left out, unless the area of a compound shape or
/// Pathfinder result paints it (`in_cut`). Other art (a colour glyph's image) by its bounds. With
/// `framed` the painted frame is left out ([`frameless_pieces`]).
fn glyph_pieces(art: &Node, framed: bool, in_cut: bool, shift: Vec2) -> Vec<Piece> {
    let mut out = Vec::new();
    add_glyph_pieces(art, framed, in_cut, in_cut, &mut out);
    let to = craft_geom::Affine::translate(shift);
    for piece in &mut out {
        piece.bounds = piece.bounds + shift;
        if let Some((contour, _)) = &mut piece.contour {
            contour.transform(to);
        }
    }
    out
}

/// [`glyph_pieces`] of `art`, without moving them, painted by what is around it when `painted`.
fn add_glyph_pieces(art: &Node, framed: bool, painted: bool, in_cut: bool, out: &mut Vec<Piece>) {
    if !art.visible {
        return;
    }
    let painted = painted || art.appearance.items.iter().any(draws);
    if let Some(children) = art.children().filter(|_| !matches!(art.kind, NodeKind::Compound { .. })) {
        if framed && art.extras().type_outlines {
            frameless_pieces(children, painted, in_cut, out);
        } else {
            for c in children {
                add_glyph_pieces(c, framed, painted, in_cut, out);
            }
        }
        return;
    }
    let Some((path, rule)) = super::pathops::node_path(art) else {
        out.extend(art.geometric_bounds().map(|bounds| Piece { bounds, contour: None }));
        return;
    };
    if !painted {
        return;
    }
    if in_cut {
        out.extend(path.bounds().map(|bounds| Piece { bounds, contour: Some((path, rule)) }));
        return;
    }
    let strokes: Vec<_> = art.appearance.painted_strokes().collect();
    for sub in &path.subpaths {
        let one = PathData::new(vec![sub.clone()]);
        let Some(glyph) = one.bounds() else { continue };
        let bp = (!strokes.is_empty()).then(|| one.to_bezpath());
        let bounds = bp.map_or(glyph, |bp| strokes.iter().fold(glyph, |b, st| b.union(st.bounds_on(&bp, glyph))));
        out.push(Piece { bounds, contour: None });
    }
}

/// [`glyph_pieces`] of `children`, the members of a group of type's outlines, without its painted
/// frame: their first piece, or the first piece of each copy when a Transform effect copied the
/// type (each copy a group of the outlines).
fn frameless_pieces(children: &[Arc<Node>], painted: bool, in_cut: bool, out: &mut Vec<Piece>) {
    let copy = |c: &Arc<Node>| matches!(c.kind, NodeKind::Group { clip: false, .. }) && !c.extras().inline_art && !c.extras().type_outlines;
    if children.len() > 1 && children.iter().all(copy) {
        for c in children.iter().filter(|c| c.visible) {
            frameless_pieces(c.children().map(Vec::as_slice).unwrap_or_default(), painted || c.appearance.items.iter().any(draws), in_cut, out);
        }
        return;
    }
    for c in children.iter().skip(1) {
        add_glyph_pieces(c, false, painted, in_cut, out);
    }
}

/// What clips the art below a container, as [`Printed`] judges what it shows of a box: a clipping
/// path, the box an opacity mask's art paints, or the area a compound shape or Pathfinder effect
/// draws (`cut`), and how far the effects of the containers around it move it. Its outline is
/// made for the first box it cuts, and kept for the others (shared by its copies).
#[derive(Clone)]
struct Clip {
    shape: std::rc::Rc<(ClipShape, std::cell::OnceCell<Option<ClipOutline>>)>,
    shift: Vec2,
    cut: bool,
}

/// What a [`Clip`] is made from.
enum ClipShape {
    /// A clip group's clipping path.
    Path(Arc<Node>),
    /// The box an opacity mask's art paints (`None`: it paints nothing).
    Rect(Option<Rect>),
    /// A compound shape or a group with a Pathfinder effect ([`cut_parts`]).
    Cut(Node),
}

/// The shape of a [`Clip`]: the areas it shows (none: all of its box) and their bounds.
struct ClipOutline {
    parts: Vec<(PathData, FillRule)>,
    bounds: Rect,
}

/// The area in square points under which what a [`Clip`] shows of a glyph counts as nothing: the
/// slivers a cut leaves where a glyph only touches the outline.
const SHOWN_AREA: f64 = 0.01;

impl Clip {
    fn new(shape: ClipShape, shift: Vec2) -> Self {
        let cut = matches!(shape, ClipShape::Cut(_));
        Self { shape: std::rc::Rc::new((shape, std::cell::OnceCell::new())), shift, cut }
    }

    /// The shape of this clip, made the first time it is asked for. `None` when it shows nothing.
    fn outline(&self, d: &Document) -> Option<&ClipOutline> {
        let (shape, outline) = &*self.shape;
        outline
            .get_or_init(|| {
                #[cfg(test)]
                CLIP_OUTLINES.with(|count| count.set(count.get() + 1));
                match shape {
                    ClipShape::Path(path) => {
                        let (path, rule) = vectorcraft_render::effects::clip_outline(path)?;
                        let path = PathData::from_bezpath(&path);
                        let bounds = path.bounds()?;
                        Some(ClipOutline { parts: vec![(path, rule)], bounds })
                    }
                    ClipShape::Rect(bounds) => bounds.map(|bounds| ClipOutline { parts: Vec::new(), bounds }),
                    ClipShape::Cut(n) => match cut_parts(d, n) {
                        Some(parts) => {
                            let bounds = parts.iter().filter_map(|(p, _)| p.bounds()).reduce(|a, b| a.union(b))?;
                            Some(ClipOutline { parts, bounds })
                        }
                        // Past its budget the members are drawn as they are.
                        None => Some(ClipOutline { parts: Vec::new(), bounds: Rect::new(-1e12, -1e12, 1e12, 1e12) }),
                    },
                }
            })
            .as_ref()
    }

    /// The bounds of what this clip shows of box `b` (`None` when it shows none of it): the box
    /// cut to the clip's shape, so a compound or curved path is judged by where it lies over the
    /// box, not by its own bounds. The area of a compound shape or Pathfinder result cuts the
    /// glyph's `contour` itself where it has one: a glyph it subtracts shows nothing. A clipping
    /// path with nothing to clip by (a symbol instance, a guide) shows nothing, as the renderer
    /// and the PDF and SVG writers hide the clipped art.
    fn shown(&self, d: &Document, b: Rect, contour: Option<&(PathData, FillRule)>) -> Option<Rect> {
        use craft_pathops::{BoolOp, DEFAULT_PRECISION, try_boolean};

        let outline = self.outline(d)?;
        let b = Some(b.intersect(outline.bounds + self.shift)).filter(|r| r.area() > 0.0)?;
        if outline.parts.is_empty() {
            return Some(b);
        }
        let back = craft_geom::Affine::translate(-self.shift);
        let (rect, rect_rule) = match contour.filter(|_| self.cut) {
            Some((contour, rule)) => {
                let mut c = contour.clone();
                c.transform(back);
                (c, *rule)
            }
            None => (PathData::from_bezpath(&(b + -self.shift).to_path(0.1)), FillRule::NonZero),
        };
        let mut shown: Option<Rect> = None;
        for (path, rule) in &outline.parts {
            #[cfg(test)]
            CLIP_CUTS.with(|count| count.set(count.get() + 1));
            match try_boolean(&rect, rect_rule, path, *rule, BoolOp::Intersect, DEFAULT_PRECISION) {
                // What the cut leaves along the outline's edges, too thin to see, shows nothing.
                Ok(cut) if cut.to_bezpath().area().abs() <= SHOWN_AREA => {}
                Ok(cut) => {
                    let part = cut.bounds().map(|r| (r + self.shift).intersect(b)).filter(|r| r.area() > 0.0);
                    shown = match (shown, part) {
                        (Some(a), Some(c)) => Some(a.union(c)),
                        (a, c) => a.or(c),
                    };
                }
                // A path too complex to cut with: the box inside its bounds.
                Err(_) => return Some(b),
            }
        }
        shown
    }
}

/// The appearance of the type path `n` draws. Type in perspective draws no type path.
fn drawn_type_path_appearance(n: &Node) -> Option<&vectorcraft_doc::Appearance> {
    match &n.kind {
        NodeKind::Text(t) if n.extras().perspective.is_none() => t.type_path_appearance(),
        _ => None,
    }
}

/// Whether the type path `n` draws has a visible stroke with a brush.
fn type_path_has_brush(n: &Node) -> bool {
    drawn_type_path_appearance(n).is_some_and(|a| a.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.visible && s.brush.is_some())))
}

/// The symbols that the shown 3D effects of the type path of `n` draw on faces the viewer sees.
fn type_path_graphic_symbols(d: &Document, n: &Node) -> Vec<String> {
    use vectorcraft_render::effects::{appearance_graphic_symbols, shown_graphic_symbols};
    let named = drawn_type_path_appearance(n).is_some_and(|a| !appearance_graphic_symbols(a).is_empty());
    n.type_path_shape().filter(|_| named).map_or_else(Vec::new, |frame| shown_graphic_symbols(d, &frame))
}

/// Type `n` whose own strokes, or with `frame` those of its type path, have a brush that the document
/// lacks in place of theirs. The strokes stay brushed ones, which some effects draw in another way.
fn without_brush_art(n: &Node, frame: bool) -> Node {
    let mut bare = n.clone();
    let items = match &mut bare.kind {
        NodeKind::Text(t) if frame => t.type_path_paint.as_deref_mut().map(|paint| &mut paint.items),
        _ => Some(&mut bare.appearance.items),
    };
    for item in items.into_iter().flatten() {
        if let AppearanceItem::Stroke(stroke) = item
            && let Some(brush) = &mut stroke.brush
        {
            *brush = Default::default();
        }
    }
    bare
}

/// The runs of `t` that print: all of them, or of area type and type on a path that don't fit, the
/// runs that their layout draws glyphs or inline graphics of.
fn drawn_runs(t: &vectorcraft_doc::TextObject) -> Vec<&TextRun> {
    laid_out_runs(t, false).runs
}

/// What [`laid_out_runs`] finds of type.
#[derive(Default)]
struct DrawnRuns<'a> {
    runs: Vec<&'a TextRun>,
    /// The index of each of [`Self::runs`] among the runs of the type.
    places: Vec<usize>,
    /// Whether the text of area type or type on a path doesn't fit.
    overflows: bool,
    layout: Option<Arc<TextLayout>>,
}

impl DrawnRuns<'_> {
    /// The fonts that these runs of `t` are drawn in, without those of runs drawn in a font its file
    /// carried, which are printed as the file drew them. A composite font counts as the parts that its
    /// characters, list markers and tab leaders use, and with a layout as those of the glyphs drawn and
    /// the Ruby readings.
    fn fonts(&self, t: &TextObject) -> Vec<UsedFont> {
        let db = vectorcraft_text::FontDb::global();
        let _fonts = db.lend_placed_fonts(t);
        let file = in_file_fonts(t);
        let composite = |r: &TextRun| db.composite_font(&r.style.font_family).is_some();
        let uses_layout = |r: &TextRun| r.inline.is_some() || composite(r);
        let parts = self.layout.as_ref().filter(|_| self.runs.iter().any(|r| uses_layout(r))).map(|lay| db.drawn_fonts(t, lay));
        // The fonts drawn with a layout include these.
        let marks = if parts.is_none() { db.composite_control_fonts(t) } else { vec![] };
        let mut fonts = vec![];
        for (&r, &i) in self.runs.iter().zip(&self.places) {
            if file.contains(&(r.style.font_family.as_str(), r.style.font_style.as_str())) {
                continue;
            }
            match parts.as_ref().and_then(|parts| parts.get(i)).filter(|_| uses_layout(r)) {
                Some(parts) if r.inline.is_some() && !composite(r) => fonts.extend((!parts.is_empty()).then(|| font_of(&r.style))),
                Some(parts) => fonts.extend(parts.iter().map(|(family, style)| (family.clone(), style.clone(), None))),
                None if r.inline.is_none() => {
                    fonts.extend(run_fonts(r));
                    fonts.extend(marks.get(i).into_iter().flatten().map(|(family, style)| (family.clone(), style.clone(), None)));
                }
                None => {}
            }
        }
        fonts
    }
}

/// Return the drawn runs, overflow state and layout. Point type needs layout for Ruby checks and
/// readings over inline graphics.
fn laid_out_runs(t: &vectorcraft_doc::TextObject, check_ruby: bool) -> DrawnRuns<'_> {
    let inline_ruby = !t.ruby.is_empty() && t.runs.iter().any(|r| r.inline.is_some());
    if matches!(t.kind, TextKind::Point) && !check_ruby && !inline_ruby {
        return DrawnRuns { runs: t.runs.iter().collect(), places: (0..t.runs.len()).collect(), ..Default::default() };
    }
    let layout = vectorcraft_text::laid_out(t);
    let drawn: Option<BTreeSet<usize>> = (!matches!(t.kind, TextKind::Point) && layout.overflow)
        .then(|| layout.glyphs.iter().map(|g| g.run).chain(layout.inlines.iter().map(|i| i.run)).collect());
    let (places, runs) = t.runs.iter().enumerate().filter(|(i, _)| drawn.as_ref().is_none_or(|d| d.contains(i))).unzip();
    DrawnRuns { runs, places, overflows: drawn.is_some(), layout: Some(layout) }
}

/// What an export that draws type (as outlines, embedded fonts or pixels) says when `d` uses font
/// families that aren't available (their type is drawn in the fallback font, not the font it
/// names) or styles that its family doesn't have (the closest style is drawn). Type drawn in a
/// font its file carried isn't substituted.
/// Only the type the export writes counts, found on `layers` over `areas` (document space; `None`:
/// the whole of them) as [`printed_art`] finds it for Print: visible type that isn't on a template
/// layer, or that shapes a clipping path, with the type of the opacity masks, patterns, brushes and
/// symbols that art draws.
/// `hidden` names the hidden objects the export writes anyway: hidden layers alone, or every hidden
/// object. Each warning is an entry of its own; none when every font draws its type.
pub(super) fn export_font_warnings(d: &Document, layers: &[Arc<Node>], areas: Option<&[Rect]>, hidden: HiddenArtwork) -> Vec<String> {
    export_font_warnings_of(export_fonts(d, layers, areas, hidden))
}

/// The fonts that [`export_font_warnings`] counts.
fn export_fonts(d: &Document, layers: &[Arc<Node>], areas: Option<&[Rect]>, hidden: HiddenArtwork) -> BTreeSet<UsedFont> {
    // The document's own composite fonts, also when it isn't the one in front.
    let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&d.composite_fonts);
    let mut walk = Printed::for_layers(d, layers);
    walk.hidden = hidden;
    walk.children(layers, areas.map(PrintAreas::Sheet).as_ref());
    walk.fonts
}

/// The fonts that the pixels of a flattened image show: those of its backdrop within its outline `clip` and
/// of its opacity mask. `d` ends with the image.
pub(super) fn flattened_image_fonts(d: &Document, clip: &PathData) -> BTreeSet<UsedFont> {
    let Some(bounds) = clip.bounds() else { return BTreeSet::new() };
    let bounds = d.artboards.first().map_or(bounds, |a| bounds.intersect(a.rect));
    if bounds.area() <= 0.0 {
        return BTreeSet::new();
    }
    let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&d.composite_fonts);
    let outline = clip.to_bezpath();
    let mut walk = Printed::new(d);
    vectorcraft_render::effects::stroke::without_lobe_fallback(|| {
        walk.children(&d.layers, Some(&PrintAreas::ImageClip(clip, &outline, bounds)));
    });
    walk.fonts
}

/// The fonts of the type that a legacy .ai of `layers` holds as outlines or pixels, clipping outlines
/// and the hidden art it writes included. Opacity masks count only inside art made into an image.
/// `kept`: the type of a file that keeps type as text ([`KeptType`]). `None`: every font counts.
pub(super) fn legacy_ai_fonts(d: &Document, layers: &[Arc<Node>], areas: Option<&[Rect]>, kept: Option<&KeptType<'_>>) -> BTreeSet<UsedFont> {
    let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&d.composite_fonts);
    let mut walk = Printed::new(d);
    walk.hidden = HiddenArtwork::Included;
    walk.count_clip_fonts = true;
    walk.omit_masks = true;
    walk.images = Some(BTreeMap::new());
    walk.outlined_fonts(layers, areas, kept)
}

/// [`export_font_warnings`] for an SVG of `layers`, those of `d` before raster preparation. `tiny`:
/// SVG Tiny, which holds no opacity masks. `kept`: the type of a file that keeps type as text
/// ([`KeptType`]). `None`: every font counts.
pub(super) fn svg_font_warnings(d: &Document, layers: &[Arc<Node>], hidden: HiddenArtwork, tiny: bool, kept: Option<&KeptType<'_>>) -> Vec<String> {
    let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&d.composite_fonts);
    let mut walk = Printed::new(d);
    walk.hidden = hidden;
    walk.omit_masks = tiny;
    if tiny {
        walk.images = Some(BTreeMap::new());
    }
    export_font_warnings_of(walk.outlined_fonts(layers, None, kept))
}

/// The fonts that [`export_font_warnings`] counts for a PSD of `area`: the type of its merged image
/// and of `art`, what its layer records draw ([`vectorcraft_render::encode::psd::LayerReport::art`]),
/// those of hidden layers and objects included.
pub(super) fn psd_fonts(d: &Document, area: Rect, art: &[Arc<Node>]) -> BTreeSet<UsedFont> {
    let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&d.composite_fonts);
    let area = [area];
    let areas = PrintAreas::Sheet(&area);
    let fonts = |layers: &[Arc<Node>]| {
        let mut walk = Printed::for_layers(d, layers);
        walk.children(layers, Some(&areas));
        walk.fonts
    };
    // The records draw the art of the layers again, so the copies in the clipping paths of each keep to the
    // limit on their own.
    let mut used = fonts(&d.layers);
    used.extend(fonts(art));
    used
}

/// The families and styles of the runs of `t` drawn in a font its file carried
/// ([`vectorcraft_text::FontDb::file_faces`]): drawn as the file drew them, not in a substitute,
/// though the font they name isn't available.
fn in_file_fonts(t: &vectorcraft_doc::TextObject) -> Vec<(&str, &str)> {
    let faces = vectorcraft_text::FontDb::global().file_faces(t);
    t.runs.iter().zip(faces).filter(|(_, f)| f.is_some()).map(|(r, _)| (r.style.font_family.as_str(), r.style.font_style.as_str())).collect()
}

/// [`export_font_warnings`] for type set in `fonts`.
pub(super) fn export_font_warnings_of(fonts: BTreeSet<UsedFont>) -> Vec<String> {
    substitution_warnings(vectorcraft_text::FontDb::global(), fonts, ("were written", "was drawn"))
}

/// The font (family, style, version) of character style `st`.
pub(super) fn font_of(st: &vectorcraft_doc::CharStyle) -> UsedFont {
    (st.font_family.clone(), st.font_style.clone(), st.font_version.clone())
}

/// What a command that sets type in `fonts` (`text.create`, `text.setStyle`) says when they don't
/// draw it: the family isn't available (the fallback font is drawn) or doesn't have that style (its
/// closest style is drawn). Each warning is an entry of its own; none when every font draws its type.
pub(super) fn set_font_warnings(fonts: BTreeSet<UsedFont>) -> Vec<String> {
    substitution_warnings(vectorcraft_text::FontDb::global(), fonts, ("are drawn", "is drawn"))
}

/// Give the reply `out` of a command that set type in `fonts` its [`set_font_warnings`].
pub(super) fn warn_set_fonts(out: &mut Value, fonts: BTreeSet<UsedFont>) {
    list_warnings(out, &set_font_warnings(fonts));
}

/// Set `warnings` in the reply `out`: joined in `warning`, and one by one in `warningDetails`. No
/// warnings leave the reply as it is.
fn list_warnings(out: &mut Value, warnings: &[String]) {
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("; "));
        out["warningDetails"] = json!(warnings);
    }
}

/// The warnings for type set in `fonts`, with the verbs `written` and `drawn` (an export's are
/// `were written` and `was drawn`).
fn substitution_warnings(db: &vectorcraft_text::FontDb, fonts: BTreeSet<UsedFont>, (written, drawn): (&str, &str)) -> Vec<String> {
    let mut missing: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    let mut undrawn = BTreeSet::new();
    let mut styles: BTreeSet<String> = BTreeSet::new();
    for (family, style, _) in fonts {
        match db.resolve(&family, &style) {
            None => {
                undrawn.insert(family);
            }
            Some((face, vectorcraft_text::FontMatch::Missing)) => {
                missing.entry((face.family.clone(), face.style.clone())).or_default().insert(family);
            }
            Some((face, vectorcraft_text::FontMatch::Style)) => {
                styles.insert(format!("{family} {style} {drawn} in {} {}", face.family, face.style));
            }
            Some(_) => {}
        }
    }
    let mut parts = Vec::new();
    for ((family, style), names) in missing {
        parts.push(format!(
            "fonts that aren't available {written} in the fallback font, {family} {style}: {} (install them, or replace them with Find Font)",
            names.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    if !undrawn.is_empty() {
        parts.push(format!(
            "fonts that aren't available could not be drawn: {} (install them, or replace them with Find Font)",
            undrawn.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    if !styles.is_empty() {
        parts.push(format!(
            "font styles that aren't available {written} in the closest style: {} (pick a style the family has)",
            styles.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    parts
}

fn text(d: &Document, id: NodeId) -> Option<&vectorcraft_doc::TextObject> {
    match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => Some(t),
        _ => None,
    }
}

fn fonts(s: &mut Session, p: &Value) -> Result<Value> {
    if recorded_switch_or(p, "selectionOnly", false, "text.fonts")? {
        let selected = s.doc()?.selection.objects.clone();
        font_inventory(s, Some(&selected))
    } else {
        font_inventory(s, None)
    }
}

impl Session {
    /// Report unavailable fonts and styles used to draw these runs, including composite font parts,
    /// each warning as an entry of its own.
    pub fn text_font_warnings(runs: &[TextRun]) -> Vec<String> {
        set_font_warnings(runs.iter().flat_map(run_fonts).collect())
    }

    /// List the fonts in the document, or in the given objects and their symbols.
    pub fn font_inventory(&self, selected: Option<&[NodeId]>) -> Result<Value> {
        font_inventory(self, selected)
    }

    /// List text currently unavailable to a Replace Font request in its original selection, or in the whole
    /// document when the request leaves `selectionOnly` out. A `selectionOnly` that is not true or false is an
    /// error, as in `text.replaceFont`.
    pub fn skipped_font_ids(&self, params: &Value, selected: Option<&[NodeId]>) -> Result<Vec<NodeId>> {
        let (family, style) = font_param(params, "from", "text.replaceFont")?;
        let selection_only = switch_or(params, "selectionOnly", false, "text.replaceFont")?;
        let in_scope = ReplaceScope::read(self, selection_only, selected)?;
        let uses = |t: &TextObject| {
            t.runs.iter().any(|r| {
                r.style.font_family.eq_ignore_ascii_case(&family) && style.as_ref().is_none_or(|name| r.style.font_style.eq_ignore_ascii_case(name))
            })
        };
        Ok(in_scope.skipped(&self.doc()?.doc, &uses))
    }
}

/// What Replace Font looks at: the text objects in scope that the Selection tool can reach and
/// those it can't, the objects with an opacity mask (each with whether it can reach them), and the
/// symbols, patterns and brushes whose art is in scope (`None`: all of the document's, and its graph
/// designs) with those shown only by hidden or locked objects of the selection.
struct ReplaceScope {
    ids: Vec<NodeId>,
    other: Vec<NodeId>,
    masked: Vec<(NodeId, bool)>,
    resources: Option<Resources>,
    closed: Resources,
    /// The document's brushes with type in their art, in scope or not.
    brushes: StoredArt,
}

impl ReplaceScope {
    fn read(s: &Session, selection_only: bool, selected: Option<&[NodeId]>) -> Result<Self> {
        // With selectionOnly: the symbols, patterns and brushes the selection shows; those shown only
        // by hidden or locked objects keep their type, counted in `skipped`.
        let (resources, closed) = if selection_only {
            let (all, open) = selected_art(s, selected)?;
            let closed = all.difference(&open);
            (Some(open), closed)
        } else {
            (None, Resources::default())
        };
        let d = &s.doc()?.doc;
        let editable = d.editable();
        let (texts, masked) = scope(s, selection_only, selected)?;
        let (ids, other): (Vec<NodeId>, Vec<NodeId>) = texts.into_iter().partition(|id| editable(*id));
        let masked = masked.into_iter().map(|id| (id, editable(id))).collect();
        Ok(Self { ids, other, masked, resources, closed, brushes: StoredArt::read_with_type(d) })
    }

    /// The text objects in the art of opacity masks, symbols, patterns, brushes and graph designs in scope.
    fn art<'a>(&'a self, d: &'a Document) -> Vec<ArtText<'a>> {
        let mut texts = mask_texts(d, &self.masked);
        texts.extend(resource_texts(d, &self.brushes, self.resources.as_ref()));
        texts
    }

    /// The text objects in scope set in a font `uses` matches that Replace Font leaves as they are:
    /// those the Selection tool can't reach, hidden or locked text in art, and the text of the
    /// symbols, patterns and brushes shown only by hidden or locked objects of the selection.
    fn skipped(&self, d: &Document, uses: &impl Fn(&TextObject) -> bool) -> Vec<NodeId> {
        let mut ids: Vec<NodeId> = self.other.iter().copied().filter(|id| text(d, *id).is_some_and(uses)).collect();
        let art = self.art(d);
        ids.extend(art.iter().filter(|(_, t, open)| !open && uses(t)).map(|(id, ..)| *id));
        if !self.closed.is_empty() {
            let seen: HashSet<_> = art.iter().map(|(id, t, _)| (*id, std::ptr::from_ref(*t))).collect();
            let closed = resource_texts(d, &self.brushes, Some(&self.closed));
            ids.extend(closed.into_iter().filter(|(id, t, _)| !seen.contains(&(*id, std::ptr::from_ref(*t))) && uses(t)).map(|(id, ..)| id));
        }
        ids
    }
}

fn font_inventory(s: &Session, selected: Option<&[NodeId]>) -> Result<Value> {
    let (ids, masked) = scope(s, selected.is_some(), selected)?;
    let d = &s.doc()?.doc;
    let db = vectorcraft_text::FontDb::global();
    let _lent = db.lend_document_composite_fonts(&d.composite_fonts);
    // The type in the art of the opacity masks of the objects in scope, and of the symbols, patterns
    // and brushes in scope: all of them and the graph designs, or those the selection shows.
    let resources = if selected.is_some() { Some(selected_art(s, selected)?.0) } else { None };
    let brushes = StoredArt::read_with_type(d);
    let mut texts: Vec<&TextObject> = ids.iter().filter_map(|id| text(d, *id)).collect();
    let masked: Vec<(NodeId, bool)> = masked.into_iter().map(|id| (id, true)).collect();
    texts.extend(mask_texts(d, &masked).into_iter().map(|(_, t, _)| t));
    texts.extend(resource_texts(d, &brushes, resources.as_ref()).into_iter().map(|(_, t, _)| t));
    let mut found = BTreeMap::<UsedFont, InventoryFont<'_>>::new();
    for t in texts {
        let mut seen = BTreeSet::new();
        for r in &t.runs {
            let font = font_of(&r.style);
            let e = found.entry(font.clone()).or_default();
            e.runs += 1;
            e.texts.push(Cow::Borrowed(&r.text));
            if seen.insert(font) {
                e.objects += 1;
            }
        }
        add_inventory_text(db, t, &mut found);
        db.for_each_composite_ruby(t, |run, reading| {
            found.entry(font_of(&run.style)).or_default().texts.push(Cow::Owned(reading.to_owned()));
            let reading = TextObject::point(craft_geom::Point::ZERO, reading, run.style.clone());
            add_inventory_text(db, &reading, &mut found);
        });
    }
    // The face type is set in: the version it names when that one is installed.
    let face_of = |(family, style, version): &UsedFont| {
        db.resolve(family, style).map(|(f, m)| (db.face_version(family, style, version.as_deref()).unwrap_or(f), m))
    };
    let list: Vec<Value> = found
        .into_iter()
        .map(|(font, InventoryFont { runs, objects, texts, drawn })| {
            let lacking: BTreeSet<char> = drawn
                .into_iter()
                .flat_map(|((font, file), clusters)| {
                    let face = file.and_then(|id| db.face_by_id(id)).or_else(|| face_of(&font).map(|(face, _)| face));
                    clusters.into_iter().flat_map(move |(cluster, whole, mirrored)| match &face {
                        Some(face) => face.undrawn_in_cluster(&cluster, whole, mirrored),
                        None => vectorcraft_text::drawn_chars(&cluster, Digits::Default).collect(),
                    })
                })
                .filter(|c| !c.is_whitespace())
                .collect();
            let mut resolved = face_of(&font);
            let (family, style, version) = font;
            let texts: Vec<_> = texts.iter().map(Cow::as_ref).collect();
            let status = match db.composite_coverage(&family, &texts) {
                // A composite font: each character is drawn by the font of the part it falls in, and
                // the row names the face of the first part that isn't there as named.
                Some(c) => {
                    if c.status != vectorcraft_text::FontMatch::Exact {
                        resolved = c.face.map(|f| (f, c.status));
                    }
                    c.status
                }
                None => resolved.as_ref().map(|(_, m)| *m).unwrap_or(vectorcraft_text::FontMatch::Missing),
            };
            let mut row = json!({
                "family": family, "style": style, "runs": runs, "objects": objects,
                "missing": status == vectorcraft_text::FontMatch::Missing,
                "status": status.as_str(),
                "resolved": resolved.as_ref().map(|(f, _)| json!({ "family": f.family, "style": f.style })),
                "missingGlyphs": lacking.len(),
            });
            if let Some(v) = version {
                row["version"] = json!(v);
            }
            row
        })
        .collect();
    Ok(json!(list))
}

/// Grapheme clusters, each with whether it is whole rather than split across runs, and whether a bracket
/// there is drawn as the one that mirrors it ([`vectorcraft_text::MirroredBytes`]).
type DrawnClusters = BTreeSet<(String, bool, bool)>;

/// What Find Font counts for one font.
#[derive(Default)]
struct InventoryFont<'a> {
    runs: usize,
    objects: usize,
    texts: Vec<Cow<'a, str>>,
    /// The drawn clusters for each face.
    drawn: BTreeMap<(UsedFont, Option<u32>), DrawnClusters>,
}

/// Add glyph coverage for base text or a Ruby reading in the run that sets it.
fn add_inventory_text(db: &vectorcraft_text::FontDb, t: &TextObject, found: &mut BTreeMap<UsedFont, InventoryFont<'_>>) {
    // Layout splits composite type by part, then shapes the runs.
    let split = db.composite_split(t);
    let (split_runs, from) = split.as_ref().map_or((&t.runs, None), |(split, from)| (&split.runs, Some(from)));
    let file_faces = db.file_faces(t);
    let clusters = vectorcraft_text::drawn_clusters(split_runs);
    // The cluster each character is in, with its length and whether it is drawn as capitals.
    let mut places = clusters.into_iter().enumerate().flat_map(|(n, (len, capitals))| std::iter::repeat_n((n, len, capitals), len));
    let mirrored = vectorcraft_text::MirroredBytes::of(t);
    let mut end = 0;
    for (i, r) in split_runs.iter().enumerate() {
        let mut at = end;
        end += r.text.len();
        let source = from.map_or(i, |from| from.get(i).copied().unwrap_or(i));
        let Some(named) = t.runs.get(source) else { continue };
        let file = file_faces.get(source).and_then(Option::as_ref).map(|face| face.id());
        let drawn = found.entry(font_of(&named.style)).or_default().drawn.entry((font_of(&r.style), file)).or_default();
        let chars: Vec<_> = r.text.chars().zip(places.by_ref()).collect();
        // An inline graphic is drawn without a glyph.
        if r.inline.is_some() {
            continue;
        }
        for cluster in chars.chunk_by(|(_, a), (_, b)| a.0 == b.0) {
            let Some(&(_, (_, len, capitals))) = cluster.first() else { continue };
            let typed: String = cluster.iter().map(|(c, _)| *c).collect();
            drawn.insert((vectorcraft_text::cased_text(&typed, r.style.digits, capitals), cluster.len() == len, mirrored.holds(at)));
            at += typed.len();
        }
    }
}

/// The family and the style that `p` gives for `k`. A style that is null counts as left out, and so does any
/// value that is not a string while a saved step plays.
fn font_param(p: &Value, k: &str, c: &str) -> Result<(String, Option<String>)> {
    let v = p.get(k).ok_or_else(|| bad(c, format!("missing `{k}`")))?;
    let family =
        v.get("family").and_then(Value::as_str).filter(|f| !f.trim().is_empty()).ok_or_else(|| bad(c, format!("`{k}.family` is required")))?;
    let style = if v["style"].is_null() { None } else { super::recorded_text(v, "style", c)? };
    Ok((family.to_string(), style.map(str::to_string)))
}

/// The family name that type set in `font` takes, and whether it names a composite font ([`named_family`]).
/// `None` when the font isn't available. It is an error of `command` when a composite font hides the family
/// ([`refuse_hidden_family`]).
pub(super) fn family_to_set(db: &vectorcraft_text::FontDb, font: &str, style: &str, command: &str) -> Result<Option<(String, bool)>> {
    let named = named_family(db, font, style);
    if let Some((family, false)) = &named {
        refuse_hidden_family(db, family, command)?;
    }
    Ok(named)
}

/// Refuses `family`, the own name of a font that is not a composite font, when a composite font has that
/// name: type that names it is set in the composite font, which hides the font.
pub(super) fn refuse_hidden_family(db: &vectorcraft_text::FontDb, family: &str, command: &str) -> Result<()> {
    if db.composite_font(family).is_none() {
        return Ok(());
    }
    Err(bad(command, hidden_family_text(family)))
}

fn replace(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.replaceFont";
    let (ff, fs) = font_param(p, "from", C)?;
    let (tf, ts) = font_param(p, "to", C)?;
    let db = vectorcraft_text::FontDb::global();
    // Any name of the family (ヒラギノ角ゴシック) is stored as its own name (Hiragino Sans), and a
    // composite font as its own name.
    let _fonts = super::compositefonts::lend_active(s, db);
    let Some((tf, composite)) = family_to_set(db, &tf, ts.as_deref().unwrap_or("Regular"), C)? else {
        return Err(font_unavailable(C, format!("font family `{tf}` is not available")));
    };
    let matches = |st: &vectorcraft_doc::CharStyle| {
        st.font_family.eq_ignore_ascii_case(&ff) && fs.as_ref().is_none_or(|x| st.font_style.eq_ignore_ascii_case(x))
    };
    // The style a matching run is set in after the change, or `None` when the run doesn't match or
    // is already set in that family and style with no kept PostScript name, version, or Variable
    // Font settings.
    let new_style = |st: &vectorcraft_doc::CharStyle| {
        if !matches(st) {
            return None;
        }
        // An explicit style, else the closest the new family has to the old one (a composite font's
        // parts name their own styles: the run keeps its style).
        let closest = || if composite { None } else { db.face(&tf, &st.font_style).map(|f| f.style.clone()) };
        let style = ts.clone().or_else(closest).unwrap_or_else(|| st.font_style.clone());
        (st.font_family != tf || st.font_style != style || st.font_postscript.is_some() || st.font_version.is_some() || !st.font_axes.is_empty())
            .then_some(style)
    };
    // Only text the Selection tool can reach changes: not hidden or locked, in a hidden or locked
    // group or layer, or on a locked artboard. The text left in the font is counted. The type in
    // the opacity masks of the objects in scope, and in the art of the symbols, patterns and brushes
    // in scope (all of them and the graph designs, or those the selection shows), changes too, unless
    // it, a group around it in the art or the object whose mask holds it is hidden or locked.
    let selection_only = recorded_switch_or(p, "selectionOnly", false, C)?;
    let uses = |t: &TextObject| t.runs.iter().any(|r| matches(&r.style));
    // Whether a run of `t` changes.
    let changes = |t: &TextObject| t.runs.iter().any(|r| new_style(&r.style).is_some());
    let in_scope = ReplaceScope::read(s, selection_only, None)?;
    let (ids, skipped, in_art) = {
        let d = &s.doc()?.doc;
        let skipped = in_scope.skipped(d, &uses).len();
        // The text that changes: when none does, the document and its undo history stay as they are.
        let ids: Vec<NodeId> = in_scope.ids.iter().copied().filter(|id| text(d, *id).is_some_and(changes)).collect();
        let in_art = in_scope.art(d).iter().any(|(_, t, open)| *open && changes(t));
        (ids, skipped, in_art)
    };
    // The fonts the replaced runs are set in, for the warning.
    let mut set = BTreeSet::new();
    let n = if ids.is_empty() && !in_art {
        0
    } else {
        s.edit("Replace Font", |d, _| {
            let mut n = 0;
            let mut replace_in = |t: &mut TextObject| {
                let before = (composite && !t.ruby.is_empty()).then(|| t.runs.clone());
                let mut changed = false;
                for r in &mut t.runs {
                    if let Some(style) = new_style(&r.style) {
                        r.style.font_family = tf.clone();
                        r.style.font_style = style;
                        // Clear the old font's version, PostScript name, and Variable Font settings.
                        r.style.font_version = None;
                        r.style.font_postscript = None;
                        r.style.font_axes.clear();
                        set.extend(run_fonts(r));
                        changed = true;
                        n += 1;
                    }
                }
                if changed {
                    vectorcraft_text::edit::normalize(&mut t.runs);
                    set.extend(before.iter().flat_map(|runs| changed_ruby_fonts(t, runs)));
                    refresh_bounds(t);
                }
            };
            for id in &ids {
                if let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) {
                    replace_in(t);
                }
            }
            let wants = |t: &TextObject, open: bool| open && changes(t);
            edit_mask_texts(d, &in_scope.masked, &wants, &mut replace_in);
            edit_resource_texts(d, in_scope.resources.as_ref(), &wants, &mut replace_in);
            Ok(n)
        })?
    };
    let mut out = json!({ "runs": n });
    let mut warnings = Vec::new();
    if skipped > 0 {
        out["skipped"] = json!(skipped);
        warnings.push(REPLACE_SKIPPED.to_string());
    }
    warnings.extend(set_font_warnings(set));
    list_warnings(&mut out, &warnings);
    Ok(out)
}

/// Whether `n` or a descendant that is not hidden or locked, nor in a hidden or locked group,
/// shows type in a font `uses` matches: text set in it, a symbol, pattern or brush tile in `found`
/// ([`Resources::shown_by`]), or such type in the art of its opacity mask. Of the members of a compound path
/// only the text objects in them and in their masks count, as in [`art_texts`], and with `in_tile`, for the
/// art of a brush tile, none do ([`Tile::drawn_texts`]).
fn reaches(n: &Node, uses: &impl Fn(&TextObject) -> bool, found: &Resources, brushes: &Brushes<'_>, in_tile: bool) -> bool {
    let in_members = || n.children().is_some_and(|members| members.iter().any(|c| wanted(c, true, true, &|t, open| open && uses(t))));
    n.visible
        && !n.locked
        && (matches!(&n.kind, NodeKind::Text(t) if uses(t))
            || found.shown_by(n, brushes)
            || n.extras().mask.as_deref().is_some_and(|m| reaches(&m.art, uses, found, brushes, in_tile))
            || drawing_children(n).iter().any(|c| reaches(c, uses, found, brushes, in_tile))
            || (!in_tile && matches!(n.kind, NodeKind::Compound { .. }) && in_members()))
}

/// [`reaches`] for art on the face of a 3D effect, which draws the symbols and patterns of [`mapped_symbols`] and
/// [`mapped_patterns`].
fn reaches_mapped(n: &Node, uses: &impl Fn(&TextObject) -> bool, found: &Resources) -> bool {
    n.visible
        && !n.locked
        && (matches!(&n.kind, NodeKind::Text(t) if uses(t))
            || mapped_symbols(n).into_iter().any(|sym| found.mapped.contains(sym))
            || mapped_patterns(n).any(|p| found.patterns.contains(p))
            || drawing_children(n).iter().any(|c| reaches_mapped(c, uses, found)))
}

/// What Replace Font says when it left text in the font that it can't reach.
const REPLACE_SKIPPED: &str = "some text is hidden or locked, so its font wasn't replaced";

fn select_font(s: &mut Session, p: &Value) -> Result<Value> {
    let family = str_param(p, "family").ok_or_else(|| bad("select.font", "missing `family`"))?.to_string();
    let style = super::recorded_text(p, "style", "select.font")?.map(str::to_string);
    let (ids, masked) = scope(s, false, None)?;
    let d = &s.doc()?.doc;
    let within = FontScope::read(d, p)?;
    // Only text the Selection tool can reach: not hidden or locked, in a hidden or locked group
    // or layer, or on a locked artboard.
    let editable = d.editable();
    let uses = |t: &TextObject| {
        t.runs
            .iter()
            .any(|r| r.style.font_family.eq_ignore_ascii_case(&family) && style.as_ref().is_none_or(|x| r.style.font_style.eq_ignore_ascii_case(x)))
    };
    let mut hits: Vec<NodeId> = ids.into_iter().filter(|id| editable(*id) && text(d, *id).is_some_and(uses)).collect();
    // The symbols, patterns and brush tiles whose art uses the font in type that is not hidden or locked,
    // nor in a hidden or locked group of the art.
    let brushes = Brushes::of(d);
    let found = Resources::using(&brushes, &uses);
    // The objects the Selection tool can reach that show such type: the instances of those
    // symbols, the text whose inline graphics draw them, the objects that those patterns and tiles
    // paint (a compound path and not its members), and the objects whose opacity mask holds it (not
    // layers, which the Selection tool doesn't select).
    let masked: HashSet<NodeId> = masked.into_iter().collect();
    if !found.is_empty() || !masked.is_empty() {
        let texts: HashSet<NodeId> = hits.iter().copied().collect();
        let members = super::docinfo::compound_members(d.layers.iter().map(|l| &**l));
        let no_art = Resources::default();
        d.walk(&mut |n: &Node| {
            let member = members.contains(&std::ptr::from_ref(n));
            let painted = !member && found.shown_by(n, &brushes);
            // The mask of a member counts only with the text objects in it, as in `text.fonts` and
            // `text.replaceFont` for a selection ([`selected_art`]).
            let in_art = if member { &no_art } else { &found };
            let in_mask = || n.extras().mask.as_deref().is_some_and(|m| reaches(&m.art, &uses, in_art, &brushes, false));
            let shows = painted || (masked.contains(&n.id) && in_mask());
            if shows && !n.is_layer() && !texts.contains(&n.id) && editable(n.id) {
                hits.push(n.id);
            }
        });
    }
    drop(editable);
    let symbols = d.symbol_boxes();
    hits.retain(|id| within.holds(d, &symbols, *id));
    drop(symbols);
    let n = hits.len();
    s.select(|_, sel| sel.set(hits))?;
    Ok(json!({ "count": n }))
}

/// Where Select Text by Font looks: its `scope`.
enum FontScope {
    Document,
    /// The artboards' rectangles.
    Artboards(Vec<Rect>),
    /// The layers and sublayers, with what they hold.
    Layers(BTreeSet<NodeId>),
}

impl FontScope {
    fn read(d: &Document, p: &Value) -> Result<Self> {
        const C: &str = "select.font";
        let expected = || bad(C, "`scope` must be \"document\", {artboards: [index, …]} or {layers: [id, …]}");
        let scope = match p.get("scope") {
            None | Some(Value::Null) => return Ok(Self::Document),
            Some(Value::String(v)) if v == "document" => return Ok(Self::Document),
            Some(Value::Object(m)) if m.len() == 1 => m,
            Some(_) => return Err(expected()),
        };
        let list = |key: &str| -> Result<Option<&Vec<Value>>> {
            match scope.get(key) {
                None => Ok(None),
                Some(Value::Array(a)) if !a.is_empty() => Ok(Some(a)),
                Some(_) => Err(bad(C, format!("`scope.{key}` must be a non-empty array"))),
            }
        };
        if let (Some(v), Some(_)) = (scope.get("artboards"), list("artboards")?) {
            let indices = listed_artboards(d, v, "scope.artboards", C)?;
            return Ok(Self::Artboards(indices.into_iter().filter_map(|i| d.artboards.get(i)).map(|b| b.rect).collect()));
        }
        if let Some(a) = list("layers")? {
            let layer = |v: &Value| v.as_u64().map(NodeId).filter(|id| d.node(*id).is_some_and(Node::is_layer));
            return a
                .iter()
                .map(|v| layer(v).ok_or_else(|| bad(C, format!("{v} names no layer or sublayer"))))
                .collect::<Result<_>>()
                .map(Self::Layers);
        }
        Err(expected())
    }

    /// Is object `id` in the scope.
    fn holds(&self, d: &Document, symbols: &vectorcraft_doc::SymbolBoxes, id: NodeId) -> bool {
        match self {
            Self::Document => true,
            Self::Artboards(rects) => d.node(id).is_some_and(|n| rects.iter().any(|r| on_artboard(n, symbols, *r))),
            Self::Layers(layers) => d.ancestry(id).is_some_and(|a| a.iter().any(|i| layers.contains(i))),
        }
    }
}

fn font_list(s: &mut Session, p: &Value) -> Result<Value> {
    let (family, given_style) = (super::recorded_text(p, "family", "text.fontList")?, super::recorded_text(p, "style", "text.fontList")?);
    let db = vectorcraft_text::FontDb::global();
    let _fonts = super::compositefonts::lend_active(s, db);
    let result = match family {
        Some(family) => {
            if !db.has_family(family) {
                return Err(font_unavailable("text.fontList", format!("font family `{family}` is not available")));
            }
            // The name as the font spells it, a composite font's before an installed font's.
            let composite = db.composite_font(family).map(|f| f.name.clone());
            let installed = || db.family_list().iter().find(|f| f.eq_ignore_ascii_case(family)).cloned();
            let name = composite.or_else(installed).unwrap_or_else(|| family.to_string());
            let styles = db.styles(family);
            let style = given_style.map(str::to_string).or_else(|| styles.first().cloned()).unwrap_or_else(|| "Regular".into());
            let axes: Vec<Value> = db
                .face(family, &style)
                .map(|face| {
                    let axes = face.axes();
                    axes.iter()
                        .map(|a| {
                            json!({
                                "tag": String::from_utf8_lossy(&a.tag), "name": a.name, "min": a.min, "default": a.default, "max": a.max,
                                "value": face.axis_value(a.tag).unwrap_or(a.default), "hidden": a.hidden,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({ "family": name, "styles": styles, "axes": axes })
        }
        None => json!({ "families": *db.menu_family_list() }),
    };
    Ok(with_font_folder_warnings(result, vectorcraft_text::font_folder_warnings()))
}

fn with_font_folder_warnings(mut result: Value, warnings: Vec<String>) -> Value {
    if !warnings.is_empty()
        && let Some(object) = result.as_object_mut()
    {
        object.insert("warnings".into(), json!(warnings));
    }
    result
}

/// `message` followed by each of `warnings`, in order, each after "; "; `message` alone when there are none.
fn append_font_folder_warnings(mut message: String, warnings: &[String]) -> String {
    if !warnings.is_empty() {
        message.push_str("; ");
        message.push_str(&warnings.join("; "));
    }
    message
}

/// The error `command` gives for a font, family or style that is not available: `message` followed by the font
/// folder's warnings ([`vectorcraft_text::font_folder_warnings`]).
pub(crate) fn font_unavailable(command: &str, message: impl Into<String>) -> super::EngineError {
    bad(command, append_font_folder_warnings(message.into(), &vectorcraft_text::font_folder_warnings()))
}

/// The most families `text.similarFonts` takes as its `limit`.
const MAX_SIMILAR: u64 = 100_000;

fn similar_fonts(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.similarFonts";
    let db = vectorcraft_text::FontDb::global();
    let _fonts = super::compositefonts::lend_active(s, db);
    let family = match p.get("family") {
        Some(Value::String(f)) if !f.trim().is_empty() => f.as_str(),
        Some(Value::String(_)) | None => return Err(bad(C, "`family` is required")),
        Some(_) => return Err(bad(C, "`family` must be a string")),
    };
    let limit = match p.get("limit") {
        None => None,
        Some(v) => Some(
            v.as_u64()
                .filter(|n| (1..=MAX_SIMILAR).contains(n))
                .ok_or_else(|| bad(C, format!("`limit` must be a whole number from 1 to {MAX_SIMILAR}")))?,
        ),
    };
    // Any of the family's names, spelled as the font menus list it; a family they don't list is not available.
    let menu = db.menu_family_list();
    let listed = db.has_family(family).then(|| db.canonical(family, "").0).and_then(|c| menu.iter().find(|f| f.eq_ignore_ascii_case(&c)).cloned());
    let Some(family) = listed else { return Err(font_unavailable(C, format!("font family `{family}` is not available"))) };
    let mut families = db.similar_families(&family, &menu);
    if let Some(n) = limit.and_then(|n| usize::try_from(n).ok()) {
        families.truncate(n);
    }
    Ok(json!({ "family": family, "families": families }))
}

/// `text.glyphCategories`: the OpenType categories of a font's glyphs
/// ([`vectorcraft_text::FontFace::glyph_categories`]).
fn glyph_categories(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "text.glyphCategories";
    let text = |key: &str| match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(bad(C, format!("`{key}` must be a string"))),
    };
    let family = text("family")?.ok_or_else(|| bad(C, "missing `family`"))?;
    let db = vectorcraft_text::FontDb::global();
    let _fonts = super::compositefonts::lend_active(s, db);
    if !db.has_family(family) {
        return Err(font_unavailable(C, format!("font family `{family}` is not available")));
    }
    let styles = db.styles(family);
    let style = match text("style")? {
        Some(style) => styles
            .iter()
            .find(|s| s.eq_ignore_ascii_case(style))
            .cloned()
            .ok_or_else(|| font_unavailable(C, format!("style `{style}` of `{family}` is not available")))?,
        None => styles.first().cloned().unwrap_or_else(|| "Regular".into()),
    };
    let face = db.face(family, &style).ok_or_else(|| font_unavailable(C, format!("style `{style}` of `{family}` is not available")))?;
    let categories: Vec<Value> = face
        .glyph_categories()
        .iter()
        .map(|c| {
            let mut v = json!({"id": c.kind.id(), "glyphs": c.glyphs});
            if let Some(name) = &c.name {
                v["name"] = json!(name);
            }
            v
        })
        .collect();
    Ok(json!({"family": face.family, "style": face.style, "categories": categories}))
}

/// A count of the changes of the fonts every open document may draw in (Refresh Font List) and of
/// the Language packs and hyphenation exceptions its type may hyphenate with, in every session of the
/// process. A document whose [`vectorcraft_doc::Document::type_measured`] is another value has type laid
/// out in other fonts or with other packs or exceptions ([`Session::poll_fonts`]). It starts at 1, so 0
/// stays "not measured yet".
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// [`GENERATION`] now, one more once the first scan of the installed fonts ends that type was laid
/// out without ([`vectorcraft_text::FontDb::late_scans`]).
pub(crate) fn generation() -> u64 {
    GENERATION.load(std::sync::atomic::Ordering::Acquire).wrapping_add(vectorcraft_text::FontDb::global().late_scans())
}

/// The fonts every document may draw in or the hyphenation exceptions changed: every open document's type
/// is measured again ([`Session::poll_fonts`]).
pub(crate) fn fonts_changed() {
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

/// [`GENERATION`] as the Language packs last changed: type measured before it was laid out with
/// other packs.
static PACKS_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// [`PACKS_GENERATION`] now.
pub(crate) fn packs_generation() -> u64 {
    PACKS_GENERATION.load(std::sync::atomic::Ordering::Acquire)
}

/// The Language packs changed, and craft-proof reads them: every open document's type is measured
/// again, as after [`fonts_changed`].
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn packs_changed() {
    let late_scans = || vectorcraft_text::FontDb::global().late_scans();
    let mut seen = GENERATION.load(std::sync::atomic::Ordering::Acquire);
    while let Err(now) = count_packs_change(&GENERATION, &PACKS_GENERATION, seen, late_scans) {
        seen = now;
    }
}

/// Move `count` on from `seen` for a change of the Language packs, with `packs` at the
/// [`generation`] that makes with `late_scans` → the count now when another change moved it first or
/// a late scan ended meanwhile: a document may have been measured at that generation before `packs`
/// was set, so the change needs a count of its own.
#[cfg(not(target_arch = "wasm32"))]
fn count_packs_change(
    count: &std::sync::atomic::AtomicU64,
    packs: &std::sync::atomic::AtomicU64,
    seen: u64,
    late_scans: impl Fn() -> u64,
) -> std::result::Result<u64, u64> {
    use std::sync::atomic::Ordering::{AcqRel, Acquire};
    let late = late_scans();
    // Set first, so a document measured once the count moved was compared with it.
    packs.fetch_max(seen + late + 1, AcqRel);
    let counted = count.compare_exchange(seen, seen + 1, AcqRel, Acquire)?;
    if late_scans() == late { Ok(counted) } else { Err(seen + 1) }
}

/// Lay the type of every open document out again after [`fonts_changed`] or a change of the Language
/// packs, keeping the selected text `before` ([`super::font_reflow_selection`], read before the
/// change) → the warnings for the command's reply: that the selection was lost, and that area type of the
/// active document keeps its wrap shapes ([`Session::take_type_wrap_warning`]).
pub(crate) fn measure_again(s: &mut Session, before: Option<(NodeId, usize, usize)>) -> Vec<&'static str> {
    let mut selection_lost = false;
    // The Type tool takes the text that flowed as it is now, as no edit of its own or a command's.
    if s.measure_type_in_fonts_now(false).0 {
        s.notify_text_tool("text.relayout");
        selection_lost = super::restore_font_reflow_selection(s, before);
    }
    let selection = selection_lost.then_some(super::FONT_REFLOW_SELECTION_WARNING);
    selection.into_iter().chain(s.take_type_wrap_warning()).collect()
}

/// Add the font reflow warnings to a command reply.
pub(crate) fn include_reflow_warnings(reply: &mut Value, warnings: &[&str]) {
    match warnings {
        [] => {}
        [warning] => reply["warning"] = json!(warning),
        _ => {
            reply["warning"] = json!(warnings.join("; "));
            reply["warningDetails"] = json!(warnings);
        }
    }
}

pub(crate) fn rescan(s: &mut Session, _: &Value) -> Result<Value> {
    let before = super::font_reflow_selection(s);
    let db = vectorcraft_text::FontDb::global();
    #[cfg(not(target_arch = "wasm32"))]
    let faces = db.load_system_fonts();
    #[cfg(target_arch = "wasm32")]
    let faces = 0;
    // The canvas redraws type in the fonts available now (renderers lay it out again when the
    // fonts change), and the bounds follow: the type of every open document is laid out again now,
    // a step of `command.batch` after this one reading it so, and that of every state that comes
    // back later (Undo, Redo, a canceled preview) once it is current.
    fonts_changed();
    let warnings = measure_again(s, before);
    // Lent once the type is measured: each document is measured in its own composite fonts, whose
    // parts can be fonts next to the document, and the families counted are the active document's.
    let _fonts = super::compositefonts::lend_active(s, db);
    let mut report = json!({ "families": db.menu_family_list().len(), "faces": faces });
    include_reflow_warnings(&mut report, &warnings);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use vectorcraft_brush::BrushKind;
    use vectorcraft_doc::CharStyle;

    use super::*;

    /// A layer outside the walk does not take room from clipping paths in the layers it measures.
    #[test]
    fn omitted_layers_do_not_count_toward_the_clip_copy_limit() {
        use craft_geom::{Affine, shapes};
        use vectorcraft_doc::{Appearance, LayerColor, Symbol};

        let mut d = Document::new(200.0, 100.0);
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut clip = Node::path(d.alloc_id(), square.clone(), Appearance::default());
        let copying = Effect { id: "distort.transform".into(), params: json!({"moveH": 1, "copies": 2}), visible: true };
        clip.appearance.effects.push(copying);
        let member = Node::path(d.alloc_id(), square, Appearance::default_art());
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip.clone()), Arc::new(member)]);
        group.set_clips(true);
        d.symbols.push(Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(group) });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: Affine::IDENTITY });
        d.insert(Some(d.layers[0].id), 0, instance.clone()).unwrap();
        let mut omitted = Node::layer(d.alloc_id(), "Omitted", LayerColor::Preset(0));
        let mut copies = Node { id: d.alloc_id(), ..instance };
        copies.appearance.effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 1, "copies": 1000}), visible: true }; 3];
        omitted.children_mut().unwrap().push(Arc::new(copies));
        d.layers.push(Arc::new(omitted));

        let included = Printed::new(&d);
        let measured = included.without_clip_copies().unwrap();
        assert!(measured.d.symbols[0].art.clipping_path().unwrap().appearance.effects.is_empty());
        let selected = Printed::for_layers(&d, &d.layers[..1]);
        assert_eq!(selected.measured_clip(&d.layers[0], &Arc::new(clip.clone())).as_ref(), &clip);
    }

    /// Hidden art counts toward the clip copy limit only when the output enters it, and template layers do
    /// not.
    #[test]
    fn hidden_art_counts_toward_the_clip_copy_limit_when_the_walk_enters_it() {
        use craft_geom::shapes;
        use vectorcraft_doc::{Appearance, LayerColor};

        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut clip = Node::path(NodeId(700), square.clone(), Appearance::default());
        clip.appearance.effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 1, "copies": 1000}), visible: true }; 3];
        let member = Node::path(NodeId(701), square, Appearance::default_art());
        let mut group = Node::group(NodeId(702), vec![Arc::new(clip), Arc::new(member)]);
        group.set_clips(true);
        let counts = |group_visible, layer_visible, template| {
            let mut d = Document::new(200.0, 100.0);
            let mut layer = Node::layer(NodeId(703), "Clipped", LayerColor::Preset(0));
            layer.children_mut().unwrap().push(Arc::new(Node { visible: group_visible, ..group.clone() }));
            layer.visible = layer_visible;
            let NodeKind::Layer { template: is_template, .. } = &mut layer.kind else { panic!("expected a layer") };
            *is_template = template;
            d.layers.push(Arc::new(layer));
            [HiddenArtwork::Omitted, HiddenArtwork::PdfLayers, HiddenArtwork::Included].map(|hidden| {
                let mut walk = Printed::new(&d);
                walk.hidden = hidden;
                walk.without_clip_copies().is_some()
            })
        };
        assert_eq!(counts(true, true, false), [true, true, true]);
        assert_eq!(counts(false, true, false), [false, false, true]);
        assert_eq!(counts(true, false, false), [false, true, true]);
        assert_eq!(counts(true, true, true), [false, false, false]);
    }

    /// Past the limit, a clipping path that is painted, by its own fill or by that of its group, keeps its
    /// copies where the walk measures it. Any other loses them.
    #[test]
    fn painted_clips_keep_their_copies_past_the_limit() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let d = Document::new(200.0, 100.0);
        let fill = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
        for (own, visible, holder, width) in [
            (Appearance::default(), true, Appearance::default(), 10.0),
            (fill.clone(), true, Appearance::default(), 60.0),
            // A hidden path clips, but its fill does not print.
            (fill.clone(), false, Appearance::default(), 10.0),
            (Appearance::default(), true, fill.clone(), 60.0),
        ] {
            let mut clip = Node::path(NodeId(700), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), own);
            clip.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 25, "copies": 2}), visible: true });
            clip.visible = visible;
            clip.set_clipping_path(true);
            let member = Node::path(NodeId(701), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 10.0)), fill.clone());
            let mut group = Node::group(NodeId(702), vec![Arc::new(clip), Arc::new(member)]);
            group.appearance = holder.into();
            group.set_clips(true);
            let mut walk = Printed::new(&d);
            let clips = MeasuredClips::default();
            let fits = WithoutClipCopies::new((clips.layers(&d, &d.layers), clips));
            walk.measured = Some(fits).into();
            let clip = walk.own_paint_clip(&group, None).unwrap().width();
            assert!((clip - width).abs() < 1e-6, "{clip}, not {width}");
            // What the group itself paints can reach past its clip.
            if group.appearance.items.is_empty() {
                let painted = walk.painted_bounds(&group).unwrap().width();
                assert!((painted - width).abs() < 1.0, "{painted}, not {width}");
            }
            // A group further out that paints the shape of the path keeps the copies of any.
            walk.paints_around = true;
            let clip = walk.own_paint_clip(&group, None).unwrap().width();
            assert!((clip - 60.0).abs() < 1e-6, "{clip} in a painted group");
            // It does not paint the shapes in an opacity mask.
            let mut masked = Node::path(NodeId(703), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 10.0)), fill.clone());
            let paints = !group.appearance.items.is_empty();
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(group, true)));
            let clip = walk.mask_clip(&masked, Vec2::ZERO).unwrap();
            let ClipShape::Rect(Some(mask)) = &clip.shape.0 else { panic!("expected a box") };
            assert!(paints || (mask.width() - width).abs() < 1.0, "{} in a mask, not {width}", mask.width());
        }
    }

    /// Past the limit, the members that the effects of a clip group reshape, and the clip of its own fills
    /// and strokes, are measured without the copies of its clipping path, unless the group paints that path.
    #[test]
    fn reshaped_clip_groups_leave_out_clip_copies_past_the_limit() {
        use craft_geom::{Affine, shapes};
        use vectorcraft_doc::{Appearance, Symbol};

        let mut d = Document::new(400.0, 100.0);
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let fill = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(Node::path(NodeId(710), square.clone(), fill.clone())) });
        for (holder, past, width) in [
            (Appearance::default(), false, 120.0),
            (Appearance::default(), true, 20.0),
            // The fill of the group paints the copies too.
            (fill.clone(), true, 120.0),
        ] {
            let mut clip = Node::path(NodeId(700), square.clone(), Appearance::default());
            clip.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 25, "copies": 2}), visible: true });
            let member = Node::new(NodeId(701), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
            let mut group = Node::group(NodeId(702), vec![Arc::new(clip), Arc::new(member)]);
            group.appearance = holder.into();
            group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"scaleH": 200}), visible: true });
            group.set_clips(true);
            let mut walk = Printed::new(&d);
            let clips = MeasuredClips::default();
            walk.measured = past.then(|| WithoutClipCopies::new((clips.layers(&d, &d.layers), clips))).into();
            let reshaped = walk.reshaped_members(&group).unwrap();
            let clip = walk.own_paint_clip(&group, Some(&reshaped)).unwrap().width();
            assert!((clip - width).abs() < 1e-6, "{clip}, not {width}");
            let (outline, _) = vectorcraft_render::effects::clip_outline(reshaped.clipping_path().unwrap()).unwrap();
            let members = outline.bounding_box().width();
            assert!((members - width).abs() < 1e-6, "{members} in the reshaped members, not {width}");
            // Without the reshaped members, nothing tells where the effects of the group put the path.
            assert_eq!(walk.own_paint_clip(&group, None), None);
        }
    }

    /// Whether a solid keeps the brushes in it is found in the art without the copies that do not fit. The
    /// solid of the art with them is not built, which would give `None`.
    #[test]
    fn solids_are_built_without_clip_copies_past_the_limit() {
        use craft_geom::{Affine, shapes};
        use vectorcraft_doc::{Appearance, Symbol};

        let mut d = Document::new(200.0, 100.0);
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let art = Node::path(NodeId(710), square.clone(), Appearance::default_art());
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
        let mut clip = Node::path(NodeId(700), square, Appearance::default());
        clip.appearance.effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 1, "copies": 1000}), visible: true }; 3];
        let member = Node::new(NodeId(701), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        let mut solid = Node::group(NodeId(702), vec![Arc::new(clip), Arc::new(member)]);
        solid.set_clips(true);
        solid.appearance.effects.push(Effect { id: vectorcraft_render::effects::EXTRUDE.into(), params: json!({}), visible: true });
        d.insert(Some(d.layers[0].id), 0, solid.clone()).unwrap();

        let walk = Printed::new(&d);
        assert!(walk.without_clip_copies().is_some());
        assert_eq!(walk.shown_solid(&solid), Some(false));
    }

    /// Measures containers, one with a 3D effect too, and a Repeat using the clipping paths kept after the
    /// copy limit.
    #[test]
    fn drawn_font_art_uses_clips_without_copies_past_the_limit() {
        use craft_geom::shapes;
        use vectorcraft_doc::{Appearance, RepeatKind, RepeatSpec};

        let d = Document::new(200.0, 100.0);
        let square = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut clip = Node::path(NodeId(700), shapes::rectangle(square), Appearance::default());
        clip.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10, "copies": 2}), visible: true });
        let member = Node::path(NodeId(701), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0)), Appearance::default_art());
        let mut clipped = Node::group(NodeId(702), vec![Arc::new(clip), Arc::new(member)]);
        clipped.set_clips(true);

        let mut container = Node::group(NodeId(703), vec![Arc::new(clipped.clone())]);
        container.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"scaleH": 200}), visible: true });
        let mut solid = Node::group(NodeId(705), vec![Arc::new(clipped.clone())]);
        solid.appearance.effects.push(Effect { id: vectorcraft_render::effects::EXTRUDE.into(), params: json!({}), visible: true });
        let mut repeat = RepeatSpec::grid(vec![Arc::new(clipped)], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("expected a Grid") };
        (*rows, *cols) = (1, 1);
        let repeat = Node::new(NodeId(704), NodeKind::Repeat(repeat));

        let pages = [Rect::new(0.0, 0.0, 200.0, 100.0)];
        let widths = |n: &Node, over_limit| {
            let mut walk = Printed::new(&d);
            walk.pages = &pages;
            if over_limit {
                let _ = walk.measured.get_or_init(|| Some(WithoutClipCopies::new((d.clone(), MeasuredClips::default()))));
            }
            if matches!(n.kind, NodeKind::Repeat(_)) {
                walk.enter_live(n);
            } else {
                walk.enter_drawn(n, true, None);
            }
            let drawn = walk.drawn.unwrap();
            let mut widths = vec![];
            drawn.art.walk(&mut |n| {
                if let Some(clip) = n.clipping_path() {
                    let (path, _) = vectorcraft_render::effects::clip_outline(clip).unwrap();
                    widths.push(path.bounding_box().width());
                }
            });
            widths
        };
        // Each type in it is measured in the solids that this art makes.
        assert!(has_three_d(&solid));
        for (n, without_copies) in [(&container, 20.0), (&repeat, 10.0), (&solid, 10.0)] {
            assert_eq!(widths(n, true), [without_copies], "{:?}", n.id);
            assert!(widths(n, false).iter().any(|width| *width > without_copies), "{:?}", n.id);
        }
    }

    /// A change of the fonts that is counted while a change of the Language packs is being counted
    /// doesn't take its place: a document measured at the fonts' count is older than the packs.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_font_change_does_not_hide_a_change_of_the_packs() {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

        let (count, packs) = (AtomicU64::new(5), AtomicU64::new(0));
        let seen = count.load(Relaxed);
        // The fonts change, and a document is measured before the packs' count is set.
        let measured = count.fetch_add(1, Relaxed) + 1;
        assert_eq!(count_packs_change(&count, &packs, seen, || 0), Err(measured));
        assert_eq!(count_packs_change(&count, &packs, measured, || 0), Ok(measured));
        assert!(measured < packs.load(Relaxed), "its threads flow again");
        assert_eq!(count.load(Relaxed), packs.load(Relaxed), "a document measured now has the packs");
    }

    /// A first font scan that type was laid out without counts as a change too. When it ends while a
    /// change of the Language packs is being counted, a document measured right after it is older
    /// than the packs.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_late_font_scan_does_not_hide_a_change_of_the_packs() {
        use std::cell::Cell;
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

        let (count, packs) = (AtomicU64::new(5), AtomicU64::new(0));
        // The scan ends once the packs' count is set.
        let ended = Cell::new(0);
        let scan_ends = || ended.replace(1);
        let measured = count.load(Relaxed) + 1;
        assert_eq!(count_packs_change(&count, &packs, 5, scan_ends), Err(6));
        assert_eq!(count_packs_change(&count, &packs, 6, scan_ends), Ok(6));
        assert!(measured < packs.load(Relaxed), "its threads flow again");
        assert_eq!(count.load(Relaxed) + ended.get(), packs.load(Relaxed), "a document measured now has the packs");
    }

    /// An export of a clip group whose clipping path clips by the overlap of 1,100 bars across and 1,100
    /// down, too many to combine, says that it clips by only some of them. With 10 of each it does not.
    #[test]
    fn an_export_reports_a_clipping_path_that_clips_by_only_some_members() {
        for (count, partly) in [(10u32, false), (1100, true)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let bars = |across: bool| {
                let bar = |i: u32| {
                    let at = f64::from(i) * 0.5;
                    let bar = if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) };
                    craft_geom::shapes::rectangle(bar).subpaths
                };
                PathData::new((0..count).flat_map(bar).collect())
            };
            let black = vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
            let mut path = |path: PathData| Arc::new(Node::path(doc.alloc_id(), path, black.clone()));
            let members = vec![path(bars(true)), path(bars(false))];
            let art = path(craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)));
            let mut shape = Node::group(doc.alloc_id(), members.clone());
            shape.extras_mut().compound_shape = true;
            let warnings = export_type_warnings(doc, &[Arc::new(shape)], None);
            assert_eq!(warnings.iter().any(|w| w == MEMBERS_APART), partly, "{count}: {warnings:?}");

            let mut clip = Node::group(doc.alloc_id(), members);
            clip.extras_mut().clip_intersect = true;
            let set = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), art], clip: true });
            let warnings = export_type_warnings(doc, &[Arc::new(set.clone())], None);
            assert_eq!(warnings.iter().any(|w| w == PARTIAL_CLIP), partly, "{count}: {warnings:?}");
            doc.insert(Some(doc.layers[0].id), 0, set).unwrap();
            Arc::make_mut(&mut doc.layers[0]).visible = false;
            for keep in [false, true] {
                let out = s.execute("document.export", &json!({"format": "svg", "hiddenLayers": keep})).unwrap();
                let warnings = out["warnings"].as_array().map(Vec::as_slice).unwrap_or_default();
                assert_eq!(warnings.iter().any(|w| w.as_str() == Some(PARTIAL_CLIP)), keep && partly, "{count}, {keep}: {warnings:?}");
            }
        }
    }

    /// Every drawing file says that the members of a compound shape are apart, a DXF drawing also of a
    /// hidden layer, which it holds switched off. Only EMF clips, so the other files say nothing about
    /// a clipping path that clips by only some of its members.
    #[test]
    fn drawing_exports_report_art_too_complex_to_combine() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut bars = |across: bool| {
            let bar = |i: u32| {
                let at = f64::from(i) * 0.5;
                let bar = if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) };
                craft_geom::shapes::rectangle(bar).subpaths
            };
            let black = vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
            Arc::new(Node::path(doc.alloc_id(), PathData::new((0..1100).flat_map(bar).collect()), black))
        };
        let (shape_members, clip_members) = (vec![bars(true), bars(false)], vec![bars(true), bars(false)]);
        let art = bars(true);
        let mut shape = Node::group(doc.alloc_id(), shape_members);
        shape.extras_mut().compound_shape = true;
        let mut clip = Node::group(doc.alloc_id(), clip_members);
        clip.extras_mut().clip_intersect = true;
        let set = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), art], clip: true });
        let layer = doc.layers[0].id;
        for n in [shape, set] {
            doc.insert(Some(layer), 0, n).unwrap();
        }
        let found = |s: &mut Session, format: &str| {
            let out = s.execute("document.export", &json!({"format": format})).unwrap();
            let warnings = out["warnings"].as_array().cloned().unwrap_or_default();
            [MEMBERS_APART, PARTIAL_CLIP].map(|text| warnings.iter().filter(|w| w.as_str() == Some(text)).count())
        };
        for (format, expected) in [("emf", [1, 1]), ("wmf", [1, 0]), ("pict", [1, 0]), ("cmx", [1, 0]), ("dxf", [1, 0])] {
            assert_eq!(found(&mut s, format), expected, "{format}");
        }
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        Arc::make_mut(&mut doc.layers[0]).visible = false;
        assert_eq!(found(&mut s, "dxf"), [1, 0], "a hidden layer");

        // A hidden layer in a symbol is written switched off too.
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let hidden = std::mem::replace(&mut doc.layers[0], Arc::new(Node::layer(layer, "Layer", vectorcraft_doc::LayerColor::Preset(0))));
        let art = Node::group(doc.alloc_id(), vec![hidden.clone()]);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: Arc::new(art) });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: craft_geom::Affine::IDENTITY });
        doc.insert(Some(layer), 0, instance).unwrap();
        for (format, expected) in [("dxf", [1, 0]), ("wmf", [0, 0])] {
            assert_eq!(found(&mut s, format), expected, "a hidden layer in a symbol, {format}");
        }
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).layers[0] = hidden;

        // A filled compound shape in a clip group, outside its clipping path: only EMF leaves it out.
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mask = Arc::new(Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(570.0, 570.0, 590.0, 590.0)), Default::default()));
        let layer = Arc::make_mut(&mut doc.layers[0]);
        layer.visible = true;
        let members = layer.children_mut().unwrap();
        members.retain(|n| n.is_compound_shape());
        let mut shape = members.pop().unwrap();
        let black = Paint::solid(vectorcraft_doc::color::Color::BLACK);
        Arc::make_mut(&mut shape).appearance = vectorcraft_doc::Appearance::basic(black, Paint::None, 0.0).into();
        let id = doc.alloc_id();
        let set = Node::new(id, NodeKind::Group { children: vec![mask, shape], clip: true });
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(set));
        for (format, expected) in [("emf", [0, 0]), ("wmf", [1, 0]), ("pict", [1, 0]), ("cmx", [1, 0]), ("dxf", [1, 0])] {
            assert_eq!(found(&mut s, format), expected, "outside the clipping path, {format}");
        }
    }

    /// An export says that a group with a live Pathfinder effect shows its members apart when they
    /// cross too often to combine, and says nothing of one whose members it combines, of a hidden
    /// effect or of Trap, which keeps the members.
    #[test]
    fn exports_report_a_live_pathfinder_effect_that_leaves_its_members_apart() {
        for (count, id, visible, expected) in [
            (1100, "pathfinder.add", true, true),
            (4, "pathfinder.add", true, false),
            (1100, "pathfinder.subtract", true, true),
            (4, "pathfinder.subtract", true, false),
            (1100, "pathfinder.add", false, false),
            (4, "pathfinder.trap", true, false),
        ] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let mut bars = |across: bool| {
                let bar = |i: u32| {
                    let at = f64::from(i) * 0.5;
                    let bar = if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) };
                    craft_geom::shapes::rectangle(bar).subpaths
                };
                let black = vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
                Arc::new(Node::path(doc.alloc_id(), PathData::new((0..count).flat_map(bar).collect()), black))
            };
            let members = vec![bars(true), bars(false)];
            let mut group = Node::group(doc.alloc_id(), members);
            group.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params: json!({}), visible });
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, group).unwrap();
            for format in ["emf", "dxf"] {
                let out = s.execute("document.export", &json!({"format": format})).unwrap();
                let warned = out["warnings"].as_array().is_some_and(|all| all.iter().any(|w| w.as_str() == Some(MEMBERS_APART)));
                assert_eq!(warned, expected, "{format}: {count} bars each way, {id}, visible {visible}");
            }
            // Only a page that shows the group reports it.
            let doc = &s.doc_mut().unwrap().doc;
            let pages = [Rect::new(0.0, 0.0, 600.0, 600.0), Rect::new(700.0, 0.0, 1300.0, 600.0)];
            let warned = pages.map(|page| export_type_warnings(doc, &doc.layers, Some(&[page])).iter().any(|w| w == MEMBERS_APART));
            assert_eq!(warned, [expected, false], "{count} bars each way, {id}, visible {visible}");
        }
    }

    /// Whether an export of `page`, with `n` as the only object of `doc`, says that the members of an
    /// operation are apart.
    fn warns_of_members_apart(doc: &mut Document, n: &Node, page: Rect) -> bool {
        warns(doc, n, page, MEMBERS_APART)
    }

    /// Whether an export of `page`, with `n` as the only object of `doc`, gives `warning`.
    fn warns(doc: &mut Document, n: &Node, page: Rect, warning: &str) -> bool {
        *Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap() = vec![Arc::new(n.clone())];
        export_type_warnings(doc, &doc.layers, Some(&[page])).iter().any(|w| w == warning)
    }

    /// A black path over `rects`.
    fn black_boxes(id: u64, rects: impl IntoIterator<Item = Rect>) -> Arc<Node> {
        let black = vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
        let subpaths = rects.into_iter().flat_map(|r| craft_geom::shapes::rectangle(r).subpaths).collect();
        Arc::new(Node::path(NodeId(id), PathData::new(subpaths), black))
    }

    fn pathfinder(id: &str, params: Value) -> Effect {
        Effect { id: id.into(), params, visible: true }
    }

    /// Group 1000 with an Add effect on 1,100 bars across and 1,100 down, from 0 to 550 pt, too many to
    /// combine.
    fn refused_add() -> Arc<Node> {
        let at = |i: u32| f64::from(i) * 0.5;
        let across = black_boxes(1001, (0..1100).map(|i| Rect::new(0.0, at(i), 550.0, at(i) + 0.25)));
        let down = black_boxes(1002, (0..1100).map(|i| Rect::new(at(i), 0.0, at(i) + 0.25, 550.0)));
        let mut add = Node::group(NodeId(1000), vec![across, down]);
        add.appearance.effects.push(pathfinder("pathfinder.add", json!({})));
        Arc::new(add)
    }

    /// An operation too complex to combine in a group with a fill is reported for the page that shows it
    /// and not for the one that shows only another member, also when the group is moved. With a stroke of
    /// the group, which can reach the page, it is reported for both.
    #[test]
    fn an_operation_off_the_page_in_a_filled_group_is_not_reported() {
        check_reported_pages(refused_add(), MEMBERS_APART);
    }

    /// A clipping path that clips by only some of its members, in a group with a fill, is reported for the
    /// same pages as an operation there.
    #[test]
    fn a_partial_clip_off_the_page_in_a_filled_group_is_not_reported() {
        let mut clip = Node::clone(&refused_add());
        clip.appearance = Default::default();
        clip.extras_mut().clip_intersect = true;
        let children = vec![Arc::new(clip), black_boxes(1007, [Rect::new(0.0, 0.0, 20.0, 20.0)])];
        check_reported_pages(Arc::new(Node::new(NodeId(1008), NodeKind::Group { children, clip: true })), PARTIAL_CLIP);
    }

    /// Checks for which pages an export with `refused`, which lies from 0 to 550 pt, in a group with a fill
    /// gives `warning`.
    fn check_reported_pages(refused: Arc<Node>, warning: &str) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut filled = Node::group(NodeId(1003), vec![refused, black_boxes(1004, [Rect::new(700.0, 0.0, 750.0, 50.0)])]);
        filled.appearance = black_boxes(1005, []).appearance.clone();
        let mut moved = filled.clone();
        moved.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 1000}), visible: true });
        let mut stroked = filled.clone();
        stroked.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(vectorcraft_doc::color::Color::BLACK), 2.0)));
        for (what, n, x, expected) in
            [("filled", &filled, 0.0, [true, false]), ("moved", &moved, 1000.0, [true, false]), ("stroked", &stroked, 0.0, [true, true])]
        {
            let pages = [Rect::new(x, 0.0, x + 600.0, 600.0), Rect::new(x + 690.0, 0.0, x + 800.0, 600.0)];
            assert_eq!(pages.map(|page| warns(doc, n, page, warning)), expected, "{what}");
            let around = Node::group(NodeId(1006), vec![Arc::new(n.clone())]);
            assert_eq!(pages.map(|page| warns(doc, &around, page, warning)), expected, "{what}, in a group");
        }
    }

    /// An operation too complex to combine is not reported when the one around it leaves nothing of it:
    /// Crop that applies after the paint keeps only the filled object in front.
    #[test]
    fn an_operation_that_the_one_around_it_removes_is_not_reported() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let front = black_boxes(1003, [Rect::new(20.0, 20.0, 60.0, 60.0)]);
        let nested = Arc::new(Node::group(NodeId(1004), vec![refused_add()]));
        for (what, behind) in [("a member", refused_add()), ("in a member", nested)] {
            for (cropped, expected) in [(true, false), (false, true)] {
                let mut group = Node::group(NodeId(1005), vec![behind.clone(), front.clone()]);
                let crop = pathfinder("pathfinder.crop", json!({"afterPaint": true}));
                group.appearance.effects.push(Effect { visible: cropped, ..crop });
                let page = Rect::new(0.0, 0.0, 600.0, 600.0);
                assert_eq!(warns_of_members_apart(doc, &group, page), expected, "{what}, cropped {cropped}");
            }
        }
    }

    /// All the type of a clipping path shapes its region, but the type on a template layer in the
    /// opacity mask of an object in it is not drawn.
    #[test]
    fn drawn_fonts_leave_out_template_type_in_the_masks_of_a_clipping_path() {
        for in_template in [true, false] {
            let mut doc = Document::new(100.0, 80.0);
            let mut layer_of_type = |font: &str| {
                let style = CharStyle { font_family: font.into(), ..Default::default() };
                let text = TextObject::point(craft_geom::Point::new(40.0, 40.0), "x", style);
                let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
                let mut layer = Node::layer(doc.alloc_id(), "Type", vectorcraft_doc::LayerColor::Preset(0));
                if let NodeKind::Layer { children, template, .. } = &mut layer.kind {
                    children.push(Arc::new(text));
                    *template = in_template;
                }
                layer
            };
            let (mut shape, mask) = (layer_of_type("Region Font"), layer_of_type("Mask Font"));
            let masked = shape.children_mut().unwrap().first_mut().unwrap();
            Arc::make_mut(masked).extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            let clip = Node::group(doc.alloc_id(), vec![Arc::new(shape)]);
            let set = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip)], clip: true });

            let mut walk = Printed::new(&doc);
            walk.children(&[Arc::new(set)], None);
            let families: Vec<String> = walk.fonts.into_iter().map(|(family, ..)| family).collect();
            let expected: &[&str] = if in_template { &["Region Font"] } else { &["Mask Font", "Region Font"] };
            assert_eq!(families, expected, "on a template layer: {in_template}");
        }
    }

    /// A live object in a clipping path shapes its region without its opacity mask, so the type in
    /// the mask is not drawn.
    #[test]
    fn drawn_fonts_leave_out_the_masks_of_live_objects_that_shape_a_region() {
        let mut doc = Document::new(100.0, 80.0);
        let mut text = |font: &str| {
            let style = CharStyle { font_family: font.into(), ..Default::default() };
            let text = TextObject::point(craft_geom::Point::new(40.0, 40.0), "x", style);
            Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
        };
        let (shape, mask) = (text("Region Font"), text("Mask Font"));
        let repeat = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(shape)], 5.0, 5.0);
        let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(repeat));
        repeat.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
        repeat.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        let mut layer = Node::layer(doc.alloc_id(), "Type", vectorcraft_doc::LayerColor::Preset(0));
        if let NodeKind::Layer { children, template, .. } = &mut layer.kind {
            children.push(Arc::new(repeat));
            *template = true;
        }
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 720.0, 10.0, 730.0));
        let square = Node::path(doc.alloc_id(), square, Default::default());
        let clip = Node::group(doc.alloc_id(), vec![Arc::new(square), Arc::new(layer)]);
        let set = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip)], clip: true });

        let families = |areas: Option<&PrintAreas<'_>>| -> Vec<String> {
            let mut walk = Printed::new(&doc);
            walk.children(&[Arc::new(set.clone())], areas);
            walk.fonts.into_iter().map(|(family, ..)| family).collect()
        };
        assert_eq!(families(None), ["Region Font"]);
        // The square keeps the region on this page, which the Repeat with its shadow is off.
        let page = [Rect::new(0.0, 700.0, 100.0, 780.0)];
        assert!(families(Some(&PrintAreas::Sheet(&page))).is_empty());
    }

    /// A Repeat that shapes a region clips by the type on a template layer in it, which it doesn't
    /// draw elsewhere. What a clip group in it clips, and the art of symbols, shape nothing.
    #[test]
    fn drawn_fonts_hold_template_type_in_a_live_object_that_shapes_a_region() {
        let mut doc = Document::new(100.0, 80.0);
        let mut template_type = |font: &str, in_template: bool| {
            let style = CharStyle { font_family: font.into(), ..Default::default() };
            let text = TextObject::point(craft_geom::Point::new(40.0, 40.0), "x", style);
            let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            let mut layer = Node::layer(doc.alloc_id(), "Type", vectorcraft_doc::LayerColor::Preset(0));
            if let NodeKind::Layer { children, template, .. } = &mut layer.kind {
                children.push(Arc::new(text));
                *template = in_template;
            }
            Arc::new(layer)
        };
        let (drawn, region) = (template_type("Drawn Font", false), template_type("Region Font", true));
        let (clipped, symbol) = (template_type("Clipped Font", true), template_type("Symbol Font", true));
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art: symbol, dynamic: false });
        let mark = NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Default::default() };
        let mark = Arc::new(Node::new(doc.alloc_id(), mark));
        let mut square = |y: f64| {
            let square = craft_geom::shapes::rectangle(Rect::new(0.0, y, 10.0, y + 10.0));
            Arc::new(Node::path(doc.alloc_id(), square, Default::default()))
        };
        let (mask, on_page) = (square(0.0), square(720.0));
        let mut mask_on_top = square(0.0);
        Arc::make_mut(&mut mask_on_top).set_clipping_path(true);
        let nested = Arc::new(Node::new(doc.alloc_id(), NodeKind::Group { children: vec![mask, clipped.clone()], clip: true }));
        let below = Arc::new(Node::new(doc.alloc_id(), NodeKind::Group { children: vec![clipped, mask_on_top], clip: true }));
        let mut repeat = |source: Vec<Arc<Node>>| Node::new(doc.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(source, 5.0, 5.0)));
        let (all, only_template) = (repeat(vec![drawn, region.clone(), nested, below, mark]), repeat(vec![region]));
        let (set, inner) = (doc.alloc_id(), doc.alloc_id());
        let clip_group = |clip: Node| Arc::new(Node::new(set, NodeKind::Group { children: vec![Arc::new(clip)], clip: true }));
        let families = |art: Arc<Node>, areas: Option<&PrintAreas<'_>>| -> Vec<String> {
            let mut walk = Printed::new(&doc);
            walk.children(&[art], areas);
            walk.fonts.into_iter().map(|(family, ..)| family).collect()
        };
        for visible in [true, false] {
            let mut clip = all.clone();
            clip.visible = visible;
            assert_eq!(families(clip_group(clip), None), ["Drawn Font", "Region Font"], "shown: {visible}");
        }
        assert_eq!(families(Arc::new(all), None), ["Drawn Font"], "outside a clipping path");
        // Only a step nearer to a hidden key shows it.
        for (steps, shown) in [(1, false), (2, true)] {
            let NodeKind::Repeat(r) = &only_template.kind else { panic!("a Repeat") };
            let mut key = (*r.source[0]).clone();
            key.visible = false;
            let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(steps), ..Default::default() };
            let blend = Node::new(inner, NodeKind::Blend { children: vec![Arc::new(key), on_page.clone()], spec: Box::new(spec) });
            assert_eq!(!families(clip_group(blend), None).is_empty(), shown, "{steps} steps from a hidden key");
        }
        // A clipped Repeater clips to its boundary, the last object of its source.
        for clipped in [false, true] {
            let cell = Rect::new(30.0, 20.0, 60.0, 50.0);
            let grid = vectorcraft_doc::repeater::RepeaterGrid { clipped, ..vectorcraft_doc::repeater::RepeaterGrid::for_source(cell) };
            let mut repeater = only_template.clone();
            if let NodeKind::Repeat(r) = &mut repeater.kind {
                r.kind = vectorcraft_doc::RepeatKind::Repeater(Box::new(grid));
                r.source.push(on_page.clone());
            }
            assert_eq!(families(clip_group(repeater), None).is_empty(), clipped, "a Repeater, clipped: {clipped}");
        }

        // An effect of the Repeat can move its type onto the page.
        let page = [Rect::new(0.0, 700.0, 100.0, 780.0)];
        for moved in [false, true] {
            let mut clip = only_template.clone();
            if moved {
                let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveV": 700}), visible: true };
                clip.appearance.effects.push(effect);
            }
            // The square keeps the region on the page.
            let clip = Node::group(inner, vec![on_page.clone(), Arc::new(clip)]);
            let found = families(clip_group(clip), Some(&PrintAreas::Sheet(&page)));
            assert_eq!(!found.is_empty(), moved, "moved: {moved}");
        }
    }

    /// Each level of Repeats nested as hidden clipping paths at an opacity of 0 adds the same number of
    /// visits, and the type in the innermost one, on a template layer too, is still found.
    #[test]
    fn nested_transparent_clipping_repeats_visit_each_member_once() {
        let walk_of = |depth: usize, in_template: bool| {
            let mut doc = Document::new(100.0, 80.0);
            let style = CharStyle { font_family: "Region Font".into(), ..Default::default() };
            let text = TextObject::point(craft_geom::Point::new(40.0, 40.0), "x", style);
            let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            let mut layer = Node::layer(doc.alloc_id(), "Type", vectorcraft_doc::LayerColor::Preset(0));
            if let NodeKind::Layer { children, template, .. } = &mut layer.kind {
                children.push(Arc::new(text));
                *template = in_template;
            }
            let mut art = layer;
            for _ in 0..depth {
                let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(art)], 5.0, 5.0);
                if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
                    (*rows, *cols) = (1, 1);
                }
                let mut path = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
                (path.visible, path.opacity) = (false, 0.0);
                let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0));
                let square = Node::path(doc.alloc_id(), square, Default::default());
                art = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(path), Arc::new(square)], clip: true });
            }
            let mut walk = Printed::new(&doc);
            walk.children(&[Arc::new(art)], None);
            let families: Vec<String> = walk.fonts.into_iter().map(|(family, ..)| family).collect();
            (walk.visits, families)
        };
        for in_template in [false, true] {
            let [(two, _), (four, _), (six, families)] = [2, 4, 6].map(|depth| walk_of(depth, in_template));
            assert!(four > two, "{two} visits, then {four}");
            assert_eq!(six - four, four - two, "on a template layer: {in_template}");
            assert_eq!(families, ["Region Font"], "on a template layer: {in_template}");
        }
    }

    #[test]
    fn rotated_split_trace_source_counts_only_on_its_side() {
        let mut doc = Document::new(100.0, 80.0);
        let mut blob = ImageBlob::new("image/png", vec![1]);
        blob.proxy = Some(blob.bytes.clone());
        doc.images.insert("linked".into(), blob);
        let xf = craft_geom::Affine::rotate(std::f64::consts::FRAC_PI_4);
        let im = ImageObject {
            key: "linked".into(),
            width: 20,
            height: 20,
            xf,
            link: Some("photo.png".into()),
            placement: Default::default(),
            pixels: None,
        };
        let mut source = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im)));
        source.visible = false;
        let mut trace = Node::group(doc.alloc_id(), vec![Arc::new(source)]);
        trace.extras_mut().trace = Some(Box::new(json!({"view": "split", "split": 0.5})));
        let trace = Arc::new(trace);
        let opts = vectorcraft_render::RenderOptions { trace_views: true, ..Default::default() };
        let source_side = Rect::new(-1.0, 5.0, 1.0, 7.0);
        let traced_side = Rect::new(4.0, 13.0, 6.0, 15.0);
        let bounds = xf.transform_rect_bbox(Rect::new(0.0, 0.0, 10.0, 20.0));
        assert!(bounds.contains_rect(traced_side));
        for (page, expected) in [(source_side, 1), (traced_side, 0)] {
            let pages = [page];
            let sheet = PrintAreas::Sheet(&pages);
            let mut walk = Printed::new(&doc);
            walk.fallbacks = Some(PrintedFallbacks::default());
            walk.trace_options = Some(&opts);
            walk.children(std::slice::from_ref(&trace), Some(&sheet));
            assert_eq!(walk.fallbacks.unwrap().images.len(), expected, "{page:?}");
        }
    }

    /// The steps of a blend can show a pattern that neither key shows: that of a hidden key's fill at 0%
    /// opacity, next to a key with a plain fill.
    #[test]
    fn printed_fonts_hold_the_type_in_a_pattern_that_only_the_steps_of_a_blend_show() {
        let mut doc = Document::new(100.0, 80.0);
        let style = CharStyle { font_family: "Tile Font".into(), ..Default::default() };
        let text = TextObject::point(craft_geom::Point::new(0.0, 10.0), "x", style);
        let tile = Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text))));
        doc.patterns.push(vectorcraft_doc::PatternDef::new("Letters", vec![tile]));
        let mut key = |x: f64, paint: Paint, opacity: f32| {
            let mut appearance = vectorcraft_doc::Appearance::basic(paint, Paint::None, 0.0);
            appearance.fill_mut().unwrap().opacity = opacity;
            Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), appearance)
        };
        let mut hidden = key(0.0, Paint::Pattern { pattern: "Letters".into(), xf: Default::default() }, 0.0);
        hidden.visible = false;
        let shown = key(60.0, Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
        let keys = vec![Arc::new(hidden), Arc::new(shown)];
        let blend = Arc::new(Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) }));
        let pages = [Rect::new(0.0, 0.0, 100.0, 80.0)];
        for areas in [None, Some(&PrintAreas::Sheet(&pages))] {
            let mut walk = Printed::new(&doc);
            walk.children(std::slice::from_ref(&blend), areas);
            let families: Vec<String> = walk.fonts.into_iter().map(|(family, ..)| family).collect();
            assert_eq!(families, ["Tile Font"]);
        }
    }

    /// An image or a placed document in a live object that shapes a region gives only its frame. Its
    /// art is not output, so nothing is reported about it.
    #[test]
    fn images_in_a_live_object_that_shapes_a_region_are_not_reported() {
        let mut doc = Document::new(100.0, 80.0);
        let mut linked = ImageBlob::new("image/png", vec![1]);
        linked.proxy = Some(linked.bytes.clone());
        doc.images.insert("linked".into(), linked);
        doc.images.insert("embedded".into(), ImageBlob::new("image/png", vec![2]));
        let mut image = |key: &str, link: Option<vectorcraft_doc::LinkInfo>| {
            let xf = craft_geom::Affine::IDENTITY;
            let im = ImageObject { key: key.into(), width: 20, height: 20, xf, link, placement: Default::default(), pixels: None };
            Arc::new(Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im))))
        };
        let source = vec![image("linked", Some("photo.png".into())), image("embedded", None)];
        // The steps of the blend show its hidden key.
        let mut keys = source.clone();
        Arc::make_mut(&mut keys[0]).visible = false;
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(2), ..Default::default() };
        let placed = vectorcraft_doc::PlacedDocument {
            link: "logo.vectorcraft".into(),
            key: "unread".into(),
            bounding: false,
            page_box: Default::default(),
            width: 20.0,
            height: 20.0,
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        };
        let placed = Arc::new(Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placed))));
        let grid = |source| NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(source, 5.0, 5.0));
        let cases = [
            ("a Repeat", grid(source), (1, 1, 2)),
            ("a Blend", NodeKind::Blend { children: keys, spec: Box::new(spec) }, (1, 1, 2)),
            ("a placed document", grid(vec![placed]), (0, 0, 1)),
        ];
        let live = doc.alloc_id();
        let square = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), Default::default());
        let square = Arc::new(square);
        let (group, set) = (doc.alloc_id(), doc.alloc_id());
        let reported = |children: Vec<Arc<Node>>| {
            let mut walk = Printed::new(&doc);
            walk.fallbacks = Some(PrintedFallbacks::default());
            walk.raster_inputs = Some(BTreeSet::new());
            walk.preflight = Some(PreflightType::default());
            walk.children(&[Arc::new(Node::new(group, NodeKind::Group { children, clip: true }))], None);
            (walk.fallbacks.unwrap().images.len(), walk.raster_inputs.unwrap().len(), walk.preflight.unwrap().images.len())
        };
        for (case, kind, drawn) in cases {
            let mut layer = Node::layer(set, "Shape", vectorcraft_doc::LayerColor::Preset(0));
            layer.children_mut().unwrap().push(Arc::new(Node::new(live, kind)));
            assert_eq!(reported(vec![square.clone(), Arc::new(layer.clone())]), drawn, "{case} that is drawn");
            let mut hidden = layer.clone();
            hidden.visible = false;
            assert_eq!(reported(vec![Arc::new(hidden), square.clone()]), (0, 0, 0), "{case} in a hidden clipping path");
            if let NodeKind::Layer { template, .. } = &mut layer.kind {
                *template = true;
            }
            assert_eq!(reported(vec![Arc::new(layer), square.clone()]), (0, 0, 0), "{case} on a template layer in a shown one");
        }
    }

    /// A preview two files deep has the same key in vectors and in a raster effect, also when a symbol of
    /// the document has the name that the file inside would take, so that its names get a number, and when
    /// the file inside stores the image under a key that starts as the names of placed files do.
    #[test]
    fn a_preview_in_a_nested_file_has_one_key_in_vectors_and_in_effects() {
        let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
        let placed = |key: &str, id: u64| {
            let p = vectorcraft_doc::PlacedDocument {
                link: "/missing/nested-preview-key.vectorcraft".into(),
                key: key.into(),
                bounding: false,
                page_box: Default::default(),
                width: 20.0,
                height: 20.0,
                xf: craft_geom::Affine::IDENTITY,
                placement: Default::default(),
            };
            (p.clone(), Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p))))
        };
        let data = ImageBlob::new("application/json", b"nested-preview-key".to_vec());

        let mut badge = Document::new(20.0, 20.0);
        let mut photo = ImageBlob::new("image/png", vec![1]);
        photo.proxy = Some(photo.bytes.clone());
        // The key of the second photo is one that a file saved for an older version stores.
        let photos = [("photo", 901), ("placed:asset/photo", 906)].map(|(key, id)| {
            badge.images.insert(key.into(), photo.clone());
            let xf = craft_geom::Affine::IDENTITY;
            let link = Some("photo.png".into());
            let image = ImageObject { key: key.into(), width: 20, height: 20, xf, link, placement: Default::default(), pixels: None };
            Arc::new(Node::new(NodeId(id), NodeKind::Image(Box::new(image))))
        });
        let badge_art = Node::group(NodeId(900), photos.to_vec());

        let mut card = Document::new(20.0, 20.0);
        let (p, node) = placed("key-badge", 902);
        card.images.insert(p.key.clone(), data.clone());
        card.keep_placed_read(&p, data.bytes.clone(), (badge, badge_art, frame));
        let card_art = Node::group(NodeId(903), vec![Arc::new(node)]);

        let mut doc = Document::new(100.0, 80.0);
        let (p, node) = placed("key-card", 904);
        doc.images.insert(p.key.clone(), data.clone());
        doc.keep_placed_read(&p, data.bytes.clone(), (card, card_art, frame));
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, node.clone()).unwrap();

        for (name, keys) in [
            ("Mark", ["placed:placed:key-card/key-badge/photo", "placed:placed:key-card/key-badge/placed:asset/photo"]),
            (
                "placed:placed:key-card/key-badge/Mark",
                ["placed:placed:key-card/key-badge~2/photo", "placed:placed:key-card/key-badge~2/placed:asset/photo"],
            ),
        ] {
            let mut doc = doc.clone();
            let art = Arc::new(Node::group(NodeId(905), vec![]));
            doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art, dynamic: false });
            let _reads = doc.nest_placed_reads();
            let mounted = doc.with_placed_art();
            let mut walk = Printed::new(&mounted);
            walk.fallbacks = Some(PrintedFallbacks::default());
            walk.children(&mounted.layers, None);
            let expected = BTreeSet::from(keys.map(str::to_owned));
            assert_eq!(walk.fallbacks.unwrap().images, expected, "in vectors, with the symbol {name}");
            assert_eq!(rasterized_fallbacks(&mounted, &node).0.images, expected, "in an effect, with the symbol {name}");
        }
    }

    /// Type of a clipping path counts only where the page shows it, on a template layer too, also
    /// when the layer has a fill or a shadow of its own. A Transform effect of the layer can move the
    /// type onto the page.
    #[test]
    fn type_of_a_clipping_path_off_the_page_is_not_drawn() {
        let page = [Rect::new(0.0, 0.0, 100.0, 80.0)];
        let effect = |id: &str, params: Value| Some(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
        let shift = effect("distort.transform", json!({"moveH": -360}));
        let shadow = effect("stylize.dropShadow", json!({}));
        for (in_template, filled, own_effect) in
            [(true, false, &None), (false, false, &None), (true, true, &None), (true, false, &shadow), (true, false, &shift)]
        {
            for (x, drawn) in [(40.0, true), (400.0, *own_effect == shift)] {
                let mut doc = Document::new(100.0, 80.0);
                let style = CharStyle { font_family: "Region Font".into(), ..Default::default() };
                let text = TextObject::point(craft_geom::Point::new(x, 40.0), "x", style);
                let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
                let mut layer = Node::layer(doc.alloc_id(), "Type", vectorcraft_doc::LayerColor::Preset(0));
                if let NodeKind::Layer { children, template, .. } = &mut layer.kind {
                    children.push(Arc::new(text));
                    *template = in_template;
                }
                if filled {
                    layer.appearance.set_fill(Paint::solid(vectorcraft_color::Color::BLACK));
                }
                layer.appearance.effects.extend(own_effect.clone());
                // The square keeps the region on the page.
                let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
                let square = Node::path(doc.alloc_id(), square, Default::default());
                let clip = Node::group(doc.alloc_id(), vec![Arc::new(square), Arc::new(layer)]);
                let set = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip)], clip: true });

                let mut walk = Printed::new(&doc);
                walk.children(&[Arc::new(set)], Some(&PrintAreas::Sheet(&page)));
                assert_eq!(
                    !walk.fonts.is_empty(),
                    drawn,
                    "on a template layer: {in_template}, filled: {filled}, effect: {own_effect:?}, type at x {x}"
                );
            }
        }
    }

    #[test]
    fn font_list_includes_warnings_only_when_the_folder_has_problems() {
        let result = json!({ "families": ["A"] });
        assert_eq!(with_font_folder_warnings(result.clone(), Vec::new()), result);
        assert_eq!(
            with_font_folder_warnings(result, vec!["folder id differs".into(), "font file is missing".into()]),
            json!({ "families": ["A"], "warnings": ["folder id differs", "font file is missing"] }),
        );
    }

    #[test]
    fn font_error_includes_warnings_only_when_the_folder_has_problems() {
        let message = "font family `Example` is not available";
        assert_eq!(append_font_folder_warnings(message.into(), &[]), message);
        assert_eq!(
            append_font_folder_warnings(message.into(), &["folder id differs".into(), "font file is missing".into()]),
            "font family `Example` is not available; folder id differs; font file is missing",
        );
    }

    /// Replace Font leaves hidden and locked text in its font, and text inside a hidden or locked
    /// group or layer, and says so. Text on a visible, unlocked template layer is changed.
    #[test]
    fn replace_font_skips_hidden_and_locked_text() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let text = |s: &mut Session, y: i32| {
            s.execute("text.create", &json!({"x": 10, "y": y, "text": "Serif", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap()
        };
        let mut ids = vec![];
        for y in [20, 40, 60, 80, 100] {
            ids.push(text(&mut s, y));
        }
        for (id, group, cmd) in
            [(ids[1], false, "object.hide"), (ids[2], false, "object.lock"), (ids[3], true, "object.hide"), (ids[4], true, "object.lock")]
        {
            s.execute("select.set", &json!({"ids": [id]})).unwrap();
            if group {
                s.execute("object.group", &json!({})).unwrap();
            }
            s.execute(cmd, &json!({})).unwrap();
        }
        let mut layer_text = |props: &[Value]| {
            let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
            let id = text(&mut s, 140);
            for p in props {
                let mut p = p.clone();
                p["id"] = json!(layer);
                s.execute("layer.setProps", &p).unwrap();
            }
            id
        };
        ids.push(layer_text(&[json!({"visible": false})]));
        ids.push(layer_text(&[json!({"locked": true})]));
        // Template on locks the layer; unlocking it makes its text editable again.
        let template = layer_text(&[json!({"template": true}), json!({"locked": false})]);
        let family = |s: &Session, id: u64| text_family(s, id);
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(r["runs"], 2, "{r}");
        assert_eq!(r["skipped"], 6, "{r}");
        assert_eq!(r["warning"], REPLACE_SKIPPED, "{r}");
        assert_eq!(family(&s, ids[0]), "Source Sans 3");
        assert_eq!(family(&s, template), "Source Sans 3");
        for id in &ids[1..] {
            assert_eq!(family(&s, *id), "Source Serif 4", "object {id}");
        }
        // The font stays in the document's list while the skipped text uses it.
        let fams: Vec<String> =
            s.execute("text.fonts", &json!({})).unwrap().as_array().unwrap().iter().map(|f| f["family"].as_str().unwrap().to_string()).collect();
        assert_eq!(fams, ["Source Sans 3", "Source Serif 4"]);
        // Only skipped text left: nothing changes, and the warning says why.
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!((r["runs"].clone(), r["skipped"].clone(), r["warning"].clone()), (json!(0), json!(6), json!(REPLACE_SKIPPED)), "{r}");
        // A plain replacement carries no warning.
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Source Sans 3"}, "to": {"family": "Inter"}})).unwrap();
        assert_eq!(r, json!({"runs": 2}));
    }

    /// Replace Font adds no undo step when no run changes: only locked text uses the font, no text
    /// uses it, or the text is already set in the new font and style.
    #[test]
    fn replace_font_that_changes_nothing_adds_no_undo_step() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let serif = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Serif", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap();
        let sans = s.execute("text.create", &json!({"x": 10, "y": 60, "text": "Sans", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [serif]})).unwrap();
        s.execute("object.lock", &json!({})).unwrap();
        let steps = |s: &Session| s.doc().unwrap().history.undo.len();
        let before = steps(&s);
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(r, json!({"runs": 0, "skipped": 1, "warning": REPLACE_SKIPPED, "warningDetails": [REPLACE_SKIPPED]}));
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Nothing Uses This"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(r, json!({"runs": 0}));
        let style = text(&s.doc().unwrap().doc, NodeId(sans)).unwrap().runs[0].style.font_style.clone();
        let r =
            s.execute("text.replaceFont", &json!({"from": {"family": "Source Sans 3"}, "to": {"family": "Source Sans 3", "style": style}})).unwrap();
        assert_eq!(r, json!({"runs": 0}));
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Source Sans 3"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(r, json!({"runs": 0}));
        assert_eq!(steps(&s), before);
        // A change is still one step.
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Source Sans 3"}, "to": {"family": "Inter"}})).unwrap();
        assert_eq!(r, json!({"runs": 1}));
        assert_eq!(steps(&s), before + 1);
        assert_eq!(text_family(&s, sans), "Inter");
    }

    /// Replace Font into the family and style type already shows in takes away the PostScript name
    /// an opened file gave its font, as one undo step; done again, it changes nothing.
    #[test]
    fn replace_font_clears_kept_postscript_name_in_same_family_and_style() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let made = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Sans", "font": "Source Sans 3"})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("expected text") };
        let style = &mut t.runs[0].style;
        style.font_postscript = Some("MissingFont-Regular".to_string());
        let p = json!({"from": {"family": style.font_family}, "to": {"family": style.font_family, "style": style.font_style}});

        let steps = |s: &Session| s.doc().unwrap().history.undo.len();
        let before = steps(&s);
        assert_eq!(s.execute("text.replaceFont", &p).unwrap(), json!({"runs": 1}));
        assert_eq!(text(&s.doc().unwrap().doc, id).unwrap().runs[0].style.font_postscript, None);
        assert_eq!(steps(&s), before + 1);
        assert_eq!(s.execute("text.replaceFont", &p).unwrap(), json!({"runs": 0}));
        assert_eq!(steps(&s), before + 1);
    }

    /// Change and Change All add no undo step when the type in a symbol's art already has the new
    /// font, and a change to that type is still one step.
    #[test]
    fn replace_font_in_symbols_that_changes_nothing_adds_no_undo_step() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Sans", "font": "Source Sans 3"})).unwrap()["id"].clone();
        s.execute("symbol.new", &json!({"name": "Mark", "ids": [id]})).unwrap();
        let mut on_layers = 0;
        s.doc().unwrap().doc.walk(|n| on_layers += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!(on_layers, 0, "the type is only in the symbol");
        let family = |s: &Session| symbol_texts(&s.doc().unwrap().doc, None)[0].0.runs[0].style.font_family.clone();
        let style = symbol_texts(&s.doc().unwrap().doc, None)[0].0.runs[0].style.font_style.clone();
        let steps = |s: &Session| s.doc().unwrap().history.undo.len();
        let before = steps(&s);
        // New Symbol selects the instance: Change (the selection) and Change All.
        for selection_only in [true, false] {
            for to in [json!({"family": "Source Sans 3"}), json!({"family": "Source Sans 3", "style": style})] {
                let p = json!({"from": {"family": "Source Sans 3"}, "to": to, "selectionOnly": selection_only});
                assert_eq!(s.execute("text.replaceFont", &p).unwrap(), json!({"runs": 0}), "{p}");
            }
        }
        assert_eq!(steps(&s), before);
        // A change is still one step, with the instance selected and without.
        let r =
            s.execute("text.replaceFont", &json!({"from": {"family": "Source Sans 3"}, "to": {"family": "Inter"}, "selectionOnly": true})).unwrap();
        assert_eq!(r, json!({"runs": 1}));
        assert_eq!(steps(&s), before + 1);
        assert_eq!(family(&s), "Inter");
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Inter"}, "to": {"family": "Source Serif 4"}})).unwrap();
        assert_eq!(r, json!({"runs": 1}));
        assert_eq!(steps(&s), before + 2);
        assert_eq!(family(&s), "Source Serif 4");
    }

    #[test]
    fn find_font_checks_ruby_in_the_composite_font_that_sets_it() {
        const MIX: &str = "Ruby Inventory Mix";
        const INSTALLED: &str = "Source Sans 3";
        const UNASSIGNED: &str = "\u{0378}";
        for (reading, start, status, glyphs) in
            [(None, 0, "exact", 0), (Some("ab"), 0, "exact", 0), (Some(UNASSIGNED), 1, "exact", 0), (Some("\u{0378}\u{0378}"), 0, "missing", 1)]
        {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
            let font = json!({
                "name": MIX,
                "parts": {"kanji": {"font": INSTALLED}},
                "custom": [{"name": "Reading", "characters": UNASSIGNED, "font": "No Such Ruby Part Family"}]
            });
            s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
            let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": "AB", "size": 40, "font": MIX})).unwrap()["id"].clone();
            s.execute("text.setRangeStyle", &json!({"id": id, "start": 1, "end": 2, "font": INSTALLED})).unwrap();
            if let Some(reading) = reading {
                s.execute("type.ruby", &json!({"ids": [id], "text": reading, "start": start, "end": start + 1})).unwrap();
            }
            let inventory = s.execute("text.fonts", &json!({})).unwrap();
            let row = inventory.as_array().unwrap().iter().find(|f| f["family"] == MIX).unwrap();
            assert_eq!(row["status"], status, "{inventory}");
            assert_eq!(row["missingGlyphs"], glyphs, "{inventory}");
            assert_eq!(row["runs"], 1, "{inventory}");
            assert_eq!(row["objects"], 1, "{inventory}");
        }
    }

    /// The fonts of the symbols' art: Find Font lists them, and Change All replaces them, leaving
    /// hidden or locked type in the art as it is.
    #[test]
    fn find_font_reaches_the_type_in_symbols() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let mut ids = vec![];
        for y in [20, 40, 60] {
            ids.push(s.execute("text.create", &json!({"x": 10, "y": y, "text": "Serif", "font": "Source Serif 4"})).unwrap()["id"].clone());
        }
        s.execute("symbol.new", &json!({"name": "Mark", "ids": ids})).unwrap();
        s.edit("Hide and lock", |d, _| {
            let art = Arc::make_mut(&mut d.symbols[0].art);
            let members = art.children_mut().unwrap();
            Arc::make_mut(&mut members[1]).visible = false;
            Arc::make_mut(&mut members[2]).locked = true;
            Ok(())
        })
        .unwrap();
        let mut on_layers = 0;
        s.doc().unwrap().doc.walk(|n| on_layers += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!(on_layers, 0, "the type is only in the symbol");
        let fonts = s.execute("text.fonts", &json!({})).unwrap();
        assert_eq!(
            (fonts[0]["family"].as_str(), fonts[0]["runs"].as_u64(), fonts[0]["objects"].as_u64()),
            (Some("Source Serif 4"), Some(3), Some(3)),
            "{fonts}"
        );
        // New Symbol selects the instance, which shows the symbol's type.
        assert_eq!(s.execute("text.fonts", &json!({"selectionOnly": true})).unwrap(), fonts);
        s.execute("select.set", &json!({"ids": []})).unwrap();
        assert_eq!(s.execute("text.fonts", &json!({"selectionOnly": true})).unwrap(), json!([]));
        // Find selects the symbol's instance, also when it is inside another symbol's instance.
        let mut instances = vec![];
        s.doc().unwrap().doc.walk(|n| {
            if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                instances.push(n.id);
            }
        });
        assert_eq!(instances.len(), 1);
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, instances);
        s.execute("symbol.new", &json!({"name": "Outer", "ids": [instances[0].0]})).unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 1);
        assert_ne!(s.doc().unwrap().selection.objects, instances);
        assert_eq!(s.execute("select.font", &json!({"family": "Inter"})).unwrap()["count"], 0);
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!((r["runs"].as_u64(), r["skipped"].as_u64()), (Some(1), Some(2)), "{r}");
        let family = |s: &Session| symbol_texts(&s.doc().unwrap().doc, None)[0].0.runs[0].style.font_family.clone();
        let families: Vec<String> = symbol_texts(&s.doc().unwrap().doc, None).iter().map(|(t, _)| t.runs[0].style.font_family.clone()).collect();
        assert_eq!(families, ["Source Sans 3", "Source Serif 4", "Source Serif 4"]);
        // Find leaves out instances whose symbol uses the font only in hidden or locked type.
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 0);
        // Only the selection: with nothing selected, the symbols' art stays as it is.
        let sans_to_inter = json!({"from": {"family": "Source Sans 3"}, "to": {"family": "Inter"}, "selectionOnly": true});
        assert_eq!(s.execute("text.replaceFont", &sans_to_inter).unwrap(), json!({"runs": 0}));
        assert_eq!(family(&s), "Source Sans 3");
        // With the instance that Find selects, the selection's fonts and Change reach its symbols' type.
        assert_eq!(s.execute("select.font", &json!({"family": "Source Sans 3"})).unwrap()["count"], 1);
        let fonts = s.execute("text.fonts", &json!({"selectionOnly": true})).unwrap();
        let rows: Vec<(&str, u64)> = fonts.as_array().unwrap().iter().map(|f| (f["family"].as_str().unwrap(), f["runs"].as_u64().unwrap())).collect();
        assert_eq!(rows, [("Source Sans 3", 1), ("Source Serif 4", 2)]);
        assert_eq!(s.execute("text.replaceFont", &sans_to_inter).unwrap()["runs"].as_u64(), Some(1));
        assert_eq!(family(&s), "Inter");
        // While the symbol is edited, its type on the editing layer is counted once.
        s.execute("symbol.edit", &json!({"name": "Mark"})).unwrap();
        let fonts = s.execute("text.fonts", &json!({})).unwrap();
        let serif = fonts.as_array().unwrap().iter().find(|f| f["family"] == "Source Serif 4").unwrap();
        assert_eq!((serif["runs"].as_u64(), serif["objects"].as_u64()), (Some(2), Some(2)), "{fonts}");
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Inter"}, "to": {"family": "Source Serif 4"}})).unwrap();
        assert_eq!(r["runs"].as_u64(), Some(1), "{r}");
        s.execute("symbol.exitEditing", &json!({})).unwrap();
        // A selected locked instance: its symbols' fonts are listed, and Change leaves them, counted.
        let mut outer = vec![];
        s.doc().unwrap().doc.walk(|n| {
            if matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Outer") {
                outer.push(n.id.0);
            }
        });
        assert_eq!(outer.len(), 1);
        s.execute("select.set", &json!({"ids": outer})).unwrap();
        s.execute("object.lock", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": outer})).unwrap();
        assert_eq!(s.execute("text.fonts", &json!({"selectionOnly": true})).unwrap()[0]["runs"], 3);
        let serif_to_sans = json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
        let r = s.execute("text.replaceFont", &serif_to_sans).unwrap();
        assert_eq!((r["runs"].as_u64(), r["skipped"].as_u64()), (Some(0), Some(3)), "{r}");
        // A hidden instance in a symbol's art does not bring its symbol into the selection's scope.
        s.execute("object.unlockAll", &json!({})).unwrap();
        s.edit("Hide the inner instance", |d, _| {
            let i = d.symbols.iter().position(|sym| sym.name == "Outer").unwrap();
            let art = Arc::make_mut(&mut d.symbols[i].art);
            match art.children_mut() {
                Some(members) => Arc::make_mut(&mut members[0]).visible = false,
                None => art.visible = false,
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": outer})).unwrap();
        assert_eq!(s.execute("text.fonts", &json!({"selectionOnly": true})).unwrap(), json!([]));
        assert_eq!(s.execute("text.replaceFont", &serif_to_sans).unwrap(), json!({"runs": 0}));
    }

    /// Moves object `art` of the layers into the opacity mask of `owner` (a layer or an object).
    fn mask_with(s: &mut Session, owner: u64, art: u64) {
        s.edit("Mask", |d, _| {
            let art = d.remove(NodeId(art))?;
            d.node_mut(NodeId(owner)).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
            Ok(())
        })
        .unwrap();
    }

    /// The font families of the first runs of the text in the opacity mask of `owner`.
    fn mask_families(s: &Session, owner: u64) -> Vec<String> {
        let d = &s.doc().unwrap().doc;
        mask_texts(d, &[(NodeId(owner), true)]).iter().map(|(_, t, _)| t.runs[0].style.font_family.clone()).collect()
    }

    /// The font families of the first runs of the text in the art of pattern `name`.
    fn pattern_families(s: &Session, name: &str) -> Vec<String> {
        let d = &s.doc().unwrap().doc;
        let mut out = vec![];
        for art in &d.pattern(name).unwrap().art {
            art_texts(art, true, &mut out);
        }
        out.iter().map(|(_, t, _)| t.runs[0].style.font_family.clone()).collect()
    }

    /// The rows of `text.fonts` with `p`: family, runs and objects.
    fn font_rows(s: &mut Session, p: Value) -> Vec<(String, u64, u64)> {
        let fonts = s.execute("text.fonts", &p).unwrap();
        fonts
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (f["family"].as_str().unwrap().to_string(), f["runs"].as_u64().unwrap(), f["objects"].as_u64().unwrap()))
            .collect()
    }

    /// Find Font lists, selects and changes the type in opacity masks: on objects, on a layer,
    /// disabled and inside the art of another mask. The type in the mask of a locked object is
    /// listed and left in its font; Find selects the objects whose mask holds the type.
    #[test]
    fn find_font_reaches_the_type_in_opacity_masks() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let text = |s: &mut Session, y: i32| {
            s.execute("text.create", &json!({"x": 10, "y": y, "text": "Serif", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap()
        };
        let rect = |s: &mut Session, y: i32| {
            s.execute("shape.rectangle", &json!({"x": 0, "y": y, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let mut owners = vec![];
        for y in [20, 50, 80] {
            let owner = rect(&mut s, y);
            let t = text(&mut s, y);
            mask_with(&mut s, owner, t);
            owners.push(owner);
        }
        let (open, locked, disabled) = (owners[0], owners[1], owners[2]);
        s.execute("select.set", &json!({"ids": [locked]})).unwrap();
        s.execute("object.lock", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [disabled]})).unwrap();
        s.execute("transparency.disableOpacityMask", &json!({})).unwrap();
        // A mask whose art is an object with a mask of its own, and a layer's mask.
        let nested = rect(&mut s, 110);
        let inner = rect(&mut s, 110);
        let t = text(&mut s, 110);
        mask_with(&mut s, inner, t);
        mask_with(&mut s, nested, inner);
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let t = text(&mut s, 140);
        mask_with(&mut s, layer, t);
        let mut on_layers = 0;
        s.doc().unwrap().doc.walk(|n| on_layers += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!(on_layers, 0, "the type is only in masks");
        assert_eq!(font_rows(&mut s, json!({})), [("Source Serif 4".to_string(), 5, 5)]);
        s.execute("select.set", &json!({"ids": [open]})).unwrap();
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), [("Source Serif 4".to_string(), 1, 1)]);
        // Find selects the objects whose mask holds the type, not the locked one or the layer.
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 3);
        let mut selected = s.doc().unwrap().selection.objects.clone();
        selected.sort();
        assert_eq!(selected, [NodeId(open), NodeId(disabled), NodeId(nested)]);
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4", "scope": {"artboards": [0]}})).unwrap()["count"], 3);
        // Change All: one undo step, the locked object's mask left in its font and counted.
        let steps = |s: &Session| s.doc().unwrap().history.undo.len();
        let before = steps(&s);
        let serif_to_sans = json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Source Sans 3"}});
        let r = s.execute("text.replaceFont", &serif_to_sans).unwrap();
        assert_eq!((r["runs"].as_u64(), r["skipped"].as_u64()), (Some(4), Some(1)), "{r}");
        assert_eq!(steps(&s), before + 1);
        for owner in [open, disabled, nested, layer] {
            assert_eq!(mask_families(&s, owner), ["Source Sans 3"], "the mask of {owner}");
        }
        assert_eq!(mask_families(&s, locked), ["Source Serif 4"]);
        let r = s.execute("text.replaceFont", &serif_to_sans).unwrap();
        assert_eq!(r, json!({"runs": 0, "skipped": 1, "warning": REPLACE_SKIPPED, "warningDetails": [REPLACE_SKIPPED]}));
        assert_eq!(steps(&s), before + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        for owner in [open, disabled, nested, layer] {
            assert_eq!(mask_families(&s, owner), ["Source Serif 4"], "the mask of {owner} after Undo");
        }
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(mask_families(&s, nested), ["Source Sans 3"]);
        // While a mask is edited, its type on the editing layer is counted and changed once.
        s.execute("transparency.editOpacityMask", &json!({"id": open})).unwrap();
        assert_eq!(font_rows(&mut s, json!({})), [("Source Sans 3".to_string(), 4, 4), ("Source Serif 4".to_string(), 1, 1)]);
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Source Sans 3"}, "to": {"family": "Inter"}})).unwrap();
        assert_eq!(r["runs"].as_u64(), Some(4), "{r}");
        let families: Vec<String> = used_fonts(&s.doc().unwrap().doc).into_iter().map(|(family, ..)| family).collect();
        assert_eq!(families, ["Inter", "Source Serif 4"], "the edited mask is written back after each edit");
        s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        assert_eq!(mask_families(&s, open), ["Inter"]);
    }

    /// Find Font lists the type in pattern swatches once, also when nothing paints with them;
    /// Find selects the objects the pattern paints, and Change changes the pattern's art once for
    /// every object it paints. While a pattern is edited, its type is taken from the editing layer.
    #[test]
    fn find_font_reaches_the_type_in_patterns() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let pattern = |s: &mut Session, name: &str, font: &str| {
            let t = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": font})).unwrap()["id"].as_u64().unwrap();
            s.execute("object.pattern.make", &json!({"ids": [t], "name": name, "edit": false})).unwrap();
            s.execute("select.set", &json!({"ids": [t]})).unwrap();
            s.execute("edit.clear", &json!({})).unwrap();
        };
        pattern(&mut s, "Dots", "Source Serif 4");
        pattern(&mut s, "Unused", "Inter");
        let mut on_layers = 0;
        s.doc().unwrap().doc.walk(|n| on_layers += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!(on_layers, 0, "the type is only in patterns");
        let all = [("Inter".to_string(), 1, 1), ("Source Serif 4".to_string(), 1, 1)];
        assert_eq!(font_rows(&mut s, json!({})), all);
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 0);
        let mut painted = vec![];
        for y in [20, 60] {
            painted.push(s.execute("shape.rectangle", &json!({"x": 0, "y": y, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap());
        }
        s.execute("paint.setFill", &json!({"swatch": "Dots", "ids": painted})).unwrap();
        assert_eq!(font_rows(&mut s, json!({})), all, "a pattern's type counts once");
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 2);
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(painted[0]), NodeId(painted[1])]);
        assert_eq!(s.execute("select.font", &json!({"family": "Inter"})).unwrap()["count"], 0);
        // Only the selection: the patterns the selected objects paint with.
        s.execute("select.set", &json!({"ids": [painted[0]]})).unwrap();
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), [("Source Serif 4".to_string(), 1, 1)]);
        let steps = |s: &Session| s.doc().unwrap().history.undo.len();
        let before = steps(&s);
        let r = s
            .execute("text.replaceFont", &json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true}))
            .unwrap();
        assert_eq!(r, json!({"runs": 1}));
        assert_eq!(steps(&s), before + 1);
        assert_eq!(pattern_families(&s, "Dots"), ["Source Sans 3"]);
        assert_eq!(pattern_families(&s, "Unused"), ["Inter"]);
        // No run changes: no undo step.
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Source Sans 3"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(r, json!({"runs": 0}));
        assert_eq!(steps(&s), before + 1);
        // Change All reaches the swatch nothing paints with.
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Inter"}, "to": {"family": "Source Serif 4"}})).unwrap();
        assert_eq!(r, json!({"runs": 1}));
        assert_eq!(pattern_families(&s, "Unused"), ["Source Serif 4"]);
        // A pattern in a hidden fill doesn't show: Find doesn't select the object for its type.
        let hidden = s.execute("shape.rectangle", &json!({"x": 100, "y": 20, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Unused", "ids": [hidden]})).unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 1);
        s.edit("Hide the fill", |d, _| {
            for it in d.node_mut(NodeId(hidden)).unwrap().appearance.items.iter_mut() {
                if let AppearanceItem::Fill(f) = it {
                    f.visible = false;
                }
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 0);
        // Nor does a pattern on a stroke of no width.
        s.execute("paint.setStroke", &json!({"swatch": "Unused", "ids": [hidden]})).unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 1);
        s.edit("Thin the stroke", |d, _| {
            for it in d.node_mut(NodeId(hidden)).unwrap().appearance.items.iter_mut() {
                if let AppearanceItem::Stroke(st) = it {
                    st.width = 0.0;
                }
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 0);
        // A locked painted object: its pattern's type is listed and left in its font.
        s.execute("select.set", &json!({"ids": [painted[1]]})).unwrap();
        s.execute("object.lock", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [painted[1]]})).unwrap();
        let r =
            s.execute("text.replaceFont", &json!({"from": {"family": "Source Sans 3"}, "to": {"family": "Inter"}, "selectionOnly": true})).unwrap();
        assert_eq!((r["runs"].as_u64(), r["skipped"].as_u64()), (Some(0), Some(1)), "{r}");
        assert_eq!(s.execute("select.font", &json!({"family": "Source Sans 3"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(painted[0])]);
        // While the pattern is edited, its type on the editing layer is counted and changed once.
        s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
        let rows = font_rows(&mut s, json!({}));
        assert_eq!(rows, [("Source Sans 3".to_string(), 1, 1), ("Source Serif 4".to_string(), 1, 1)]);
        let r = s.execute("text.replaceFont", &json!({"from": {"family": "Source Sans 3"}, "to": {"family": "Inter"}})).unwrap();
        assert_eq!(r, json!({"runs": 1}));
        let families: Vec<String> = used_fonts(&s.doc().unwrap().doc).into_iter().map(|(family, ..)| family).collect();
        assert_eq!(families, ["Inter", "Source Serif 4"], "the pattern's stored art is left out while it is edited");
        s.execute("object.pattern.done", &json!({})).unwrap();
        assert_eq!(pattern_families(&s, "Dots"), ["Inter"]);
    }

    /// A scatter brush `name` made of one text for each font of `fonts`, with no object of it left on the
    /// layers.
    fn type_brush(s: &mut Session, name: &str, fonts: &[&str]) {
        let mut ids = vec![];
        for (i, font) in fonts.iter().enumerate() {
            let text = json!({"x": 10, "y": 20 + 20 * i, "text": "Ab", "font": font});
            ids.push(s.execute("text.create", &text).unwrap()["id"].clone());
        }
        s.execute("brush.new", &json!({"type": "scatter", "name": name, "ids": ids})).unwrap();
        s.execute("edit.clear", &json!({"ids": ids})).unwrap();
    }

    /// The brush and the font family of the first run of each text in the art of the stored brushes.
    fn brush_families(s: &Session) -> Vec<(String, String)> {
        let brushes = StoredArt::read_with_type(&s.doc().unwrap().doc);
        let mut out = vec![];
        for (name, _, art) in brushes.roots() {
            let mut texts = vec![];
            art_texts(art, true, &mut texts);
            out.extend(texts.iter().map(|(_, t, _)| (name.to_string(), t.runs[0].style.font_family.clone())));
        }
        out
    }

    /// Find Font, Missing Fonts and Document Info list the type in brushes, also in those that nothing
    /// paints with. Find selects the objects that a drawn stroke paints with the brush, and Change changes the
    /// open type of the brush, in one undo step. Replace Missing Fonts changes its hidden type too. An entry of
    /// the library that does not read as a brush stays as it is stored.
    #[test]
    fn find_font_reaches_the_type_in_brushes() {
        const LOST: &str = "Brush Only Family";
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        type_brush(&mut s, "Tags", &[LOST, LOST]);
        type_brush(&mut s, "Unused", &["Source Serif 4"]);
        assert_eq!(font_rows(&mut s, json!({})), [(LOST.to_string(), 2, 2), ("Source Serif 4".to_string(), 1, 1)]);
        let missing = s.execute("text.missingFonts", &json!({})).unwrap();
        assert_eq!((missing["count"].as_u64(), missing["fonts"][0]["family"].as_str()), (Some(1), Some(LOST)), "{missing}");
        let info = s.execute("document.info", &json!({"category": "fonts"})).unwrap();
        let uses: Vec<_> = info["fontUses"].as_array().unwrap().iter().map(|f| (f["font"].as_str().unwrap(), f["uses"].as_u64().unwrap())).collect();
        assert_eq!(uses, [("Brush Only Family Regular", 2), ("Source Serif 4 Regular", 1)]);

        let find = |s: &mut Session| s.execute("select.font", &json!({"family": LOST})).unwrap()["count"].as_u64();
        assert_eq!(find(&mut s), Some(0), "nothing paints with the brush");
        let mut painted = vec![];
        for y in [20, 60] {
            painted.push(s.execute("shape.rectangle", &json!({"x": 0, "y": y, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap());
        }
        s.execute("brush.apply", &json!({"name": "Tags", "ids": painted})).unwrap();
        assert_eq!(find(&mut s), Some(2));
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(painted[0]), NodeId(painted[1])]);
        let odd = json!({"name": "Odd", "type": "unknown"});
        s.edit("Hide a text and add an entry", |d, _| {
            StoredArt::read_with_type(d).edit(d, |name, _, art| {
                if name == "Tags" {
                    let texts = Arc::make_mut(art).children_mut().unwrap();
                    Arc::make_mut(&mut texts[1]).visible = false;
                }
                Ok::<(), crate::EngineError>(())
            })?;
            d.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(Value::as_array_mut).unwrap().insert(0, odd.clone());
            Ok(())
        })
        .unwrap();
        // A stroke that draws nothing shows no brush.
        let drawn = s.doc().unwrap().doc.node(NodeId(painted[1])).unwrap().appearance.stroke().unwrap().clone();
        let undrawn = [
            ("hidden", StrokeLayer { visible: false, ..drawn.clone() }),
            ("at no opacity", StrokeLayer { opacity: 0.0, ..drawn.clone() }),
            ("without a paint", StrokeLayer { paint: Paint::None, ..drawn.clone() }),
            ("of no width", StrokeLayer { width: 0.0, ..drawn }),
        ];
        let none: [(String, u64, u64); 0] = [];
        for (what, stroke) in undrawn {
            s.edit("Change the stroke", |d, _| {
                *d.node_mut(NodeId(painted[1])).unwrap().appearance.stroke_mut().unwrap() = stroke.clone();
                Ok(())
            })
            .unwrap();
            s.execute("select.set", &json!({"ids": [painted[1]]})).unwrap();
            assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), none, "a stroke {what}");
            assert_eq!(find(&mut s), Some(1), "a stroke {what}");
            assert_eq!(s.doc().unwrap().selection.objects, [NodeId(painted[0])], "a stroke {what}");
        }

        // Only the selection: the brushes the selected objects paint with.
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), [(LOST.to_string(), 2, 2)]);
        let steps = |s: &Session| s.doc().unwrap().history.undo.len();
        let before = steps(&s);
        let change = |selection_only: bool| json!({"from": {"family": LOST}, "to": {"family": "Inter"}, "selectionOnly": selection_only});
        let reply =
            |runs: u64, skipped: u64| json!({"runs": runs, "skipped": skipped, "warning": REPLACE_SKIPPED, "warningDetails": [REPLACE_SKIPPED]});
        let families = |tags: [&str; 2]| {
            [("Tags", tags[0]), ("Tags", tags[1]), ("Unused", "Source Serif 4")].map(|(name, family)| (name.to_string(), family.to_string()))
        };
        assert_eq!(s.execute("text.replaceFont", &change(true)).unwrap(), reply(1, 1));
        assert_eq!(steps(&s), before + 1);
        assert_eq!(brush_families(&s), families(["Inter", LOST]));
        // Only the hidden type is left, so Change All changes nothing.
        assert_eq!(s.execute("text.replaceFont", &change(false)).unwrap(), reply(0, 1));
        assert_eq!(steps(&s), before + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(brush_families(&s), families([LOST, LOST]));
        // The brush of a locked object keeps its type.
        s.execute("select.set", &json!({"ids": [painted[0]]})).unwrap();
        s.execute("object.lock", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [painted[0]]})).unwrap();
        assert_eq!(s.execute("text.replaceFont", &change(true)).unwrap(), reply(0, 2));

        assert_eq!(s.execute("addon.cleanup.replaceFonts", &json!({"font": "Inter"})).unwrap()["runs"], 2);
        assert_eq!(brush_families(&s), families(["Inter", "Inter"]));
        assert_eq!(s.execute("text.missingFonts", &json!({})).unwrap()["count"], 0);
        assert_eq!(s.doc().unwrap().doc.unknown[vectorcraft_brush::DOC_KEY][0], odd);
    }

    /// Find Font follows a brush to the type of a symbol in its art, and the fill and stroke of a type frame
    /// to the type of their pattern and brush.
    #[test]
    fn find_font_follows_the_paint_of_a_type_frame_and_the_symbols_in_a_brush() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let text = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "Source Serif 4"})).unwrap()["id"].clone();
        let mark = s.execute("symbol.new", &json!({"name": "Mark", "ids": [text]})).unwrap()["id"].clone();
        s.execute("brush.new", &json!({"type": "scatter", "name": "Marks", "ids": [mark]})).unwrap();
        s.execute("edit.clear", &json!({"ids": [mark]})).unwrap();
        let tile = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "JetBrains Mono"})).unwrap()["id"].clone();
        s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Tiles", "edit": false})).unwrap();
        s.execute("edit.clear", &json!({"ids": [tile]})).unwrap();
        let area = json!({"x": 20, "y": 50, "text": "Text", "font": "Inter", "area": {"width": 80, "height": 60}});
        let frame = NodeId(s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap());
        s.edit("Paint the type frame", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(frame).unwrap().kind else { panic!("not type") };
            let fill = vectorcraft_doc::pattern::pattern_paint("Tiles");
            let mut look = vectorcraft_doc::Appearance::basic(fill, Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
            look.stroke_mut().unwrap().brush = Some("Marks".into());
            t.type_path_paint = Some(Box::new(look));
            Ok(())
        })
        .unwrap();
        for family in ["Source Serif 4", "JetBrains Mono"] {
            assert_eq!(s.execute("select.font", &json!({"family": family})).unwrap()["count"], 1, "{family}");
            assert_eq!(s.doc().unwrap().selection.objects, [frame], "{family}");
        }
        let all = ["Inter", "JetBrains Mono", "Source Serif 4"].map(|family| (family.to_string(), 1, 1));
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), all);
        // A brush with art of its own draws that art in place of the pattern that paints its stroke.
        for (brush, count) in [(Some("Marks"), 0), (None, 1)] {
            s.edit("Paint the stroke with the pattern", |d, _| {
                let NodeKind::Text(t) = &mut d.node_mut(frame).unwrap().kind else { panic!("not type") };
                let look = t.type_path_paint.as_mut().unwrap();
                look.fill_mut().unwrap().paint = Paint::None;
                let stroke = look.stroke_mut().unwrap();
                stroke.paint = vectorcraft_doc::pattern::pattern_paint("Tiles");
                stroke.brush = brush.map(str::to_string);
                Ok(())
            })
            .unwrap();
            assert_eq!(s.execute("select.font", &json!({"family": "JetBrains Mono"})).unwrap()["count"], count, "{brush:?}");
        }
    }

    /// Find Font lists, selects and changes the type of a symbol that a 3D effect draws on a face: for an object
    /// with the effect, on the object itself, its fill or its stroke, for area type with the effect on its type
    /// path, and for an instance of a symbol that holds such an object. A face that is turned away, a symbol moved
    /// off its face or into the hole that a stroke leaves, and a hidden effect show no type.
    #[test]
    fn find_font_reaches_the_symbols_that_3d_effects_draw_on_faces() {
        let cases: [(&str, (&str, f64), bool, usize); _] = [
            ("an object", ("front", 0.0), true, 1),
            ("an object", ("front", 500.0), true, 0),
            ("an object", ("back", 0.0), true, 0),
            ("an object", ("front", 0.0), false, 0),
            ("a fill", ("front", 0.0), true, 1),
            ("a fill", ("front", 0.0), false, 0),
            ("a stroke", ("front", 40.0), true, 1),
            ("a stroke", ("front", 0.0), true, 0),
            ("a type path", ("front", 0.0), true, 1),
            ("a symbol instance", ("front", 0.0), true, 1),
        ];
        for (on, (face, x), visible, count) in cases {
            let case = format!("{on}, {face} face, moved by {x}, visible: {visible}");
            let made = |r: Value| r["id"].as_u64().unwrap();
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
            let label = made(s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "JetBrains Mono"})).unwrap());
            let mark = made(s.execute("symbol.new", &json!({"name": "Mark", "ids": [label]})).unwrap());
            s.execute("edit.clear", &json!({"ids": [mark]})).unwrap();
            let shape = if on == "a type path" {
                let area = json!({"x": 100, "y": 100, "text": "Text", "font": "Inter", "area": {"width": 80, "height": 60}});
                s.execute("text.create", &area)
            } else {
                s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 60}))
            };
            let mut id = made(shape.unwrap());
            s.edit("Draw the symbol on a face", |d, _| {
                let graphic = json!({"symbol": "Mark", "face": face, "x": x, "y": 0.0, "scale": 100.0, "rotation": 0.0});
                let params = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "graphics": [graphic]});
                let effect = Effect { visible, ..vectorcraft_render::effects::new_effect("threeD.extrude", &params).unwrap() };
                let n = d.node_mut(NodeId(id)).unwrap();
                if let NodeKind::Text(t) = &mut n.kind {
                    let mut look = vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 1.0);
                    look.effects.push(effect);
                    t.type_path_paint = Some(Box::new(look));
                    return Ok(());
                }
                let look = &mut n.appearance;
                let effects = match on {
                    "a fill" => &mut look.fill_mut().unwrap().effects,
                    "a stroke" => &mut look.stroke_mut().unwrap().effects,
                    _ => &mut look.effects,
                };
                effects.push(effect);
                Ok(())
            })
            .unwrap();
            if on == "a symbol instance" {
                id = made(s.execute("symbol.new", &json!({"name": "Box", "ids": [id]})).unwrap());
            }
            s.execute("select.none", &json!({})).unwrap();
            assert_eq!(s.execute("select.font", &json!({"family": "JetBrains Mono"})).unwrap()["count"], count, "{case}");
            s.execute("select.set", &json!({"ids": [id]})).unwrap();
            let rows = font_rows(&mut s, json!({"selectionOnly": true}));
            let listed: Vec<(u64, u64)> =
                rows.iter().filter(|(family, ..)| family == "JetBrains Mono").map(|(_, runs, objects)| (*runs, *objects)).collect();
            assert_eq!(listed, vec![(1, 1); count], "{case}");
            let change = json!({"from": {"family": "JetBrains Mono"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
            assert_eq!(s.execute("text.replaceFont", &change).unwrap()["runs"], count, "{case}");
        }
    }

    /// The font that the tests of art on the face of a 3D effect look for.
    const PANEL_FONT: &str = "JetBrains Mono";

    fn panel_text(s: &mut Session, font: &str) -> u64 {
        s.execute("text.create", &json!({"x": 15, "y": 35, "text": "Ab", "font": font})).unwrap()["id"].as_u64().unwrap()
    }

    fn panel_rectangle(s: &mut Session, x: u64) -> u64 {
        s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 80, "height": 60})).unwrap()["id"].as_u64().unwrap()
    }

    /// The instance that takes the place of the objects `ids`, which become the symbol `name`.
    fn panel_symbol(s: &mut Session, name: &str, ids: &[u64]) -> u64 {
        s.execute("symbol.new", &json!({"name": name, "ids": ids})).unwrap()["id"].as_u64().unwrap()
    }

    /// A rectangle whose 3D effect draws `symbol` on its front face.
    fn panel_extrude(s: &mut Session, x: u64, symbol: &str) -> u64 {
        let id = panel_rectangle(s, x);
        let params = json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "graphics": [{"symbol": symbol, "face": "front"}]});
        let effect = vectorcraft_render::effects::new_effect("threeD.extrude", &params).unwrap();
        s.edit("Map the symbol", |d, _| {
            d.node_mut(NodeId(id)).unwrap().appearance.effects.push(effect);
            Ok(())
        })
        .unwrap();
        id
    }

    fn panel_with_inner_instance(s: &mut Session) -> u64 {
        let text = panel_text(s, PANEL_FONT);
        panel_symbol(s, "Inner", &[text])
    }

    fn panel_with_inline_graphic(s: &mut Session) -> u64 {
        let inner = panel_with_inner_instance(s);
        s.execute("edit.clear", &json!({"ids": [inner]})).unwrap();
        let text = panel_text(s, "Inter");
        s.execute("text.insertInline", &json!({"id": text, "at": 1, "symbol": "Inner"})).unwrap();
        text
    }

    /// Adds the pattern "Tiles" with type in [`PANEL_FONT`].
    fn panel_pattern(s: &mut Session) {
        let tile = panel_text(s, PANEL_FONT);
        s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Tiles", "edit": false})).unwrap();
        s.execute("edit.clear", &json!({"ids": [tile]})).unwrap();
    }

    fn panel_with_pattern_fill(s: &mut Session) -> u64 {
        panel_pattern(s);
        let id = panel_rectangle(s, 10);
        s.execute("paint.setFill", &json!({"swatch": "Tiles", "ids": [id]})).unwrap();
        id
    }

    /// A line with the brush "Marks".
    fn panel_brushed_line(s: &mut Session) -> u64 {
        let id = s.execute("shape.line", &json!({"x1": 10, "y1": 50, "x2": 90, "y2": 50})).unwrap()["id"].as_u64().unwrap();
        s.execute("brush.apply", &json!({"name": "Marks", "ids": [id]})).unwrap();
        id
    }

    fn panel_with_brushed_pattern_stroke(s: &mut Session) -> u64 {
        panel_pattern(s);
        let stamp = panel_rectangle(s, 10);
        s.execute("brush.new", &json!({"type": "scatter", "name": "Marks", "ids": [stamp]})).unwrap();
        s.execute("edit.clear", &json!({"ids": [stamp]})).unwrap();
        let id = panel_brushed_line(s);
        s.edit("Set the stroke pattern", |d, _| {
            d.node_mut(NodeId(id)).unwrap().appearance.stroke_mut().unwrap().paint = vectorcraft_doc::pattern::pattern_paint("Tiles");
            Ok(())
        })
        .unwrap();
        id
    }

    fn panel_with_type_brush(s: &mut Session) -> u64 {
        type_brush(s, "Marks", &[PANEL_FONT]);
        panel_brushed_line(s)
    }

    fn panel_with_inner_effect(s: &mut Session) -> u64 {
        let inner = panel_with_inner_instance(s);
        s.execute("edit.clear", &json!({"ids": [inner]})).unwrap();
        panel_extrude(s, 10, "Inner")
    }

    fn panel_with_mask(s: &mut Session) -> u64 {
        let id = panel_rectangle(s, 10);
        let text = panel_text(s, PANEL_FONT);
        mask_with(s, id, text);
        id
    }

    /// From an object whose 3D effect draws a symbol on a face, Find Font reaches the type that the symbol's art
    /// draws there: not that of its effects, brush art and opacity masks, which it reaches from an instance of the
    /// symbol. An instance draws a brush in place of the pattern of its stroke, and a face draws the pattern.
    #[test]
    fn find_font_reads_mapped_art_without_its_effects_or_masks() {
        type PanelArt = fn(&mut Session) -> u64;
        let cases: [(&str, PanelArt, [usize; 2]); _] = [
            ("type", |s| panel_text(s, PANEL_FONT), [1, 1]),
            ("a nested symbol instance", panel_with_inner_instance, [1, 1]),
            ("an inline graphic", panel_with_inline_graphic, [1, 1]),
            ("a pattern fill", panel_with_pattern_fill, [1, 1]),
            ("a brushed stroke with a pattern", panel_with_brushed_pattern_stroke, [1, 0]),
            ("a brush with type", panel_with_type_brush, [0, 1]),
            ("an inner 3D effect", panel_with_inner_effect, [0, 1]),
            ("an opacity mask", panel_with_mask, [0, 1]),
        ];
        let change = json!({"from": {"family": PANEL_FONT}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
        for (case, build, counts) in cases {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            let art = build(&mut s);
            let instance = panel_symbol(&mut s, "Panel", &[art]);
            let mapped = panel_extrude(&mut s, 125, "Panel");

            let found = s.execute("select.font", &json!({"family": PANEL_FONT})).unwrap();
            let mut selected = s.doc().unwrap().selection.objects.clone();
            selected.sort_unstable();
            let mut expected: Vec<_> = [mapped, instance].into_iter().zip(counts).filter(|&(_, count)| count > 0).map(|(id, _)| NodeId(id)).collect();
            expected.sort_unstable();
            assert_eq!(found["count"], expected.len(), "{case}");
            assert_eq!(selected, expected, "{case}");

            for ((carrier, id), count) in [("mapped face", mapped), ("symbol instance", instance)].into_iter().zip(counts) {
                s.execute("select.set", &json!({"ids": [id]})).unwrap();
                let rows: Vec<_> =
                    font_rows(&mut s, json!({"selectionOnly": true})).into_iter().filter(|(family, ..)| family == PANEL_FONT).collect();
                assert_eq!(rows, vec![(PANEL_FONT.to_string(), 1, 1); count], "{case}, {carrier}");
                assert_eq!(s.execute("text.replaceFont", &change).unwrap()["runs"], count, "{case}, {carrier}");
                if count > 0 {
                    s.execute("edit.undo", &json!({})).unwrap();
                }
            }
        }
    }

    /// Change reaches the type of a symbol from the face that draws it, also when a locked instance of the symbol is
    /// selected too. Only the type in the symbol's opacity mask, which just the instance shows, is counted as skipped.
    #[test]
    fn replace_font_skips_only_the_mask_of_a_locked_instance_with_mapped_art() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let text = panel_text(&mut s, PANEL_FONT);
        let masked = panel_with_mask(&mut s);
        let instance = panel_symbol(&mut s, "Panel", &[text, masked]);
        let mapped = panel_extrude(&mut s, 125, "Panel");

        s.execute("select.set", &json!({"ids": [instance]})).unwrap();
        s.execute("object.lock", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [mapped, instance]})).unwrap();
        let change = json!({"from": {"family": PANEL_FONT}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
        let r = s.execute("text.replaceFont", &change).unwrap();
        assert_eq!((r["runs"].as_u64(), r["skipped"].as_u64()), (Some(1), Some(1)), "{r}");

        let panel = s.doc().unwrap().doc.symbol("Panel").unwrap();
        let mut texts = vec![];
        art_texts(&panel.art, true, &mut texts);
        let families: Vec<_> = texts.iter().map(|(_, text, _)| text.runs[0].style.font_family.as_str()).collect();
        assert_eq!(families, ["Source Sans 3", PANEL_FONT]);
    }

    /// Find Font goes from a stroke to the pattern that paints the art of its brush, and a change of the
    /// selection changes the type of that pattern.
    #[test]
    fn find_font_reaches_the_pattern_in_the_art_of_a_brush() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = |r: &Value| NodeId(r["id"].as_u64().unwrap());
        let tile = id(&s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "JetBrains Mono"})).unwrap());
        s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Tiles", "edit": false})).unwrap();
        let bar = id(&s.execute("shape.rectangle", &json!({"x": 10, "y": 80, "width": 20, "height": 10})).unwrap());
        s.edit("Add a brush", |d, _| {
            let mut art = Node::clone(d.node(bar).unwrap());
            art.appearance.fill_mut().unwrap().paint = vectorcraft_doc::pattern::pattern_paint("Tiles");
            let kind = BrushKind::Scatter(vectorcraft_brush::Scatter { art, ..Default::default() });
            vectorcraft_brush::append(d, &[Brush { name: "Filled".into(), kind }]);
            Ok(())
        })
        .unwrap();
        s.execute("edit.clear", &json!({"ids": [tile.0, bar.0]})).unwrap();
        let line = id(&s.execute("shape.line", &json!({"x1": 10, "y1": 50, "x2": 180, "y2": 50})).unwrap());
        s.execute("brush.apply", &json!({"name": "Filled", "ids": [line.0]})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "JetBrains Mono"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, [line]);
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), [("JetBrains Mono".to_string(), 1, 1)]);
        let change = json!({"from": {"family": "JetBrains Mono"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
        assert_eq!(s.execute("text.replaceFont", &change).unwrap(), json!({"runs": 1}));
        let mut texts = vec![];
        art_texts(&s.doc().unwrap().doc.pattern("Tiles").unwrap().art[0], true, &mut texts);
        let families: Vec<&str> = texts.iter().map(|(_, t, _)| t.runs[0].style.font_family.as_str()).collect();
        assert_eq!(families, ["Source Sans 3"]);
    }

    /// Selection-scoped font commands reach the type in the opacity masks of the objects an Art brush
    /// bends. Document-wide font commands reach the type in the entire brush definition.
    #[test]
    fn find_font_changes_only_the_masked_type_of_a_selected_art_brush() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let text = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
        let bar = s.execute("shape.rectangle", &json!({"x": 10, "y": 80, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.edit("Add a brush", |d, _| {
            let [mut text, mut bar] = [text, bar].map(|id| Node::clone(d.node(NodeId(id)).unwrap()));
            bar.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(text.clone(), true)));
            let mut loose_mask = text.clone();
            loose_mask.id = d.alloc_id();
            let NodeKind::Text(t) = &mut loose_mask.kind else { panic!("not type") };
            t.runs.push(t.runs[0].clone());
            t.runs[0].style.font_family = "JetBrains Mono".into();
            text.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(loose_mask, true)));
            let art = Node::group(d.alloc_id(), vec![Arc::new(bar), Arc::new(text)]);
            let kind = BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() });
            vectorcraft_brush::append(d, &[Brush { name: "Bent".into(), kind }]);
            Ok(())
        })
        .unwrap();
        s.execute("edit.clear", &json!({"ids": [text]})).unwrap();
        s.execute("brush.apply", &json!({"name": "Bent", "ids": [bar]})).unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "JetBrains Mono"})).unwrap()["count"], 0);
        assert_eq!(s.execute("select.font", &json!({"family": "Inter"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(bar)]);
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), [("Inter".to_string(), 1, 1)]);
        assert_eq!(font_rows(&mut s, json!({})), [("Inter".to_string(), 3, 3), ("JetBrains Mono".to_string(), 1, 1)]);
        let change = json!({"from": {"family": "JetBrains Mono"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
        assert_eq!(s.execute("text.replaceFont", &change).unwrap(), json!({"runs": 0}));
        for (selection_only, runs, loose_font) in [(true, 1, "Inter"), (false, 2, "Source Sans 3")] {
            let change = json!({"from": {"family": "Inter"}, "to": {"family": "Source Sans 3"}, "selectionOnly": selection_only});
            assert_eq!(s.execute("text.replaceFont", &change).unwrap(), json!({"runs": runs}));
            let families = ["Source Sans 3", loose_font, "JetBrains Mono"];
            assert_eq!(brush_families(&s), families.map(|family| ("Bent".to_string(), family.to_string())));
        }
    }

    /// A Scatter brush draws its art without an instance that draws a brushed stroke. Find and a change of the
    /// selection leave out the type in the opacity mask of such an instance, and the document's list has it.
    #[test]
    fn find_font_skips_the_mask_of_an_instance_a_scatter_brush_leaves_out() {
        use vectorcraft_brush::Scatter;
        use vectorcraft_doc::{OpacityMask, Symbol};

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = |r: &Value| NodeId(r["id"].as_u64().unwrap());
        let text = id(&s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "Inter"})).unwrap());
        let mask = id(&s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Mask", "font": "JetBrains Mono"})).unwrap());
        let line = id(&s.execute("shape.line", &json!({"x1": 10, "y1": 80, "x2": 180, "y2": 80})).unwrap());
        s.edit("Add a scatter brush", |d, _| {
            let [text, mask, mut brushed] = [text, mask, line].map(|id| Node::clone(d.node(id).unwrap()));
            brushed.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
            d.symbols.push(Symbol { name: "Brushed".into(), art: Arc::new(brushed), dynamic: false });
            let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Brushed".into(), xf: craft_geom::Affine::IDENTITY });
            instance.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            let art = Node::group(d.alloc_id(), [instance, text].map(Arc::new).into());
            let kind = BrushKind::Scatter(Scatter { art, ..Default::default() });
            vectorcraft_brush::append(d, &[Brush { name: "Tags".into(), kind }]);
            Ok(())
        })
        .unwrap();
        s.execute("edit.clear", &json!({"ids": [text.0, mask.0]})).unwrap();
        s.execute("brush.apply", &json!({"name": "Tags", "ids": [line.0]})).unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "JetBrains Mono"})).unwrap()["count"], 0);
        assert_eq!(s.execute("select.font", &json!({"family": "Inter"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, [line]);
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), [("Inter".to_string(), 1, 1)]);
        assert_eq!(font_rows(&mut s, json!({})), [("Inter".to_string(), 1, 1), ("JetBrains Mono".to_string(), 1, 1)]);
        for (family, runs) in [("JetBrains Mono", 0), ("Inter", 1)] {
            let change = json!({"from": {"family": family}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
            assert_eq!(s.execute("text.replaceFont", &change).unwrap(), json!({"runs": runs}));
        }
        assert_eq!(
            brush_families(&s),
            [("Tags", "JetBrains Mono"), ("Tags", "Source Sans 3")].map(|(name, family)| (name.to_string(), family.to_string()))
        );
    }

    /// A stroke of an image draws its brush only with an effect that gives the stroke a shape, and a guide draws
    /// no stroke. Find and the list of the selection leave out the brush of a stroke that draws nothing.
    #[test]
    fn find_font_leaves_out_the_brush_of_an_image_stroke_without_a_shape() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        type_brush(&mut s, "Tags", &["Source Serif 4"]);
        let line = s.execute("shape.line", &json!({"x1": 10, "y1": 50, "x2": 180, "y2": 50})).unwrap()["id"].as_u64().unwrap();
        s.execute("brush.apply", &json!({"name": "Tags", "ids": [line]})).unwrap();
        let [shaped, plain] = s
            .edit("Add two images and make the line a guide", |d, _| {
                let line = d.node_mut(NodeId(line)).unwrap();
                let NodeKind::Path { guide, .. } = &mut line.kind else { panic!("not a path") };
                *guide = true;
                let plain = line.appearance.clone();
                let mut shaped = plain.clone();
                let effect = Effect { id: "convertToShape.rectangle".into(), params: json!({}), visible: true };
                shaped.stroke_mut().unwrap().effects.push(effect);
                d.images.insert("image".into(), ImageBlob::new("image/png", vec![1]));
                Ok([shaped, plain].map(|appearance| {
                    let xf = craft_geom::Affine::IDENTITY;
                    let image =
                        ImageObject { key: "image".into(), width: 20, height: 20, xf, link: None, placement: Default::default(), pixels: None };
                    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
                    n.appearance = appearance;
                    let id = n.id;
                    d.insert(d.default_layer(), usize::MAX, n).unwrap();
                    id
                }))
            })
            .unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, [shaped]);
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), [("Source Serif 4".to_string(), 1, 1)]);
        s.execute("select.set", &json!({"ids": [plain.0]})).unwrap();
        let none: [(String, u64, u64); 0] = [];
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), none);
    }

    /// Change refuses a style that is not a string, for the old font and for the new one. The type, the brushes
    /// and the undo history stay. A style that is null counts as left out, and so does any other value that is
    /// not a string in a saved step.
    #[test]
    fn replace_font_refuses_a_style_that_is_not_a_string() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        type_brush(&mut s, "Tags", &["Inter"]);
        let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "Inter"})).unwrap()["id"].as_u64().unwrap());
        let change = |side: &str, style: Value| {
            let mut change = json!({"from": {"family": "Inter"}, "to": {"family": "Source Sans 3"}});
            change[side]["style"] = style;
            change
        };
        let families = |family: &str| [("Tags".to_string(), family.to_string())];
        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        for side in ["from", "to"] {
            let error = s.execute("text.replaceFont", &change(side, json!(false))).unwrap_err().to_string();
            assert!(error.contains("`style` must be a string"), "{side}: {error}");
            let st = s.doc().unwrap();
            assert_eq!(text(&st.doc, id), text(&before, id), "{side}");
            assert_eq!(st.doc.unknown[vectorcraft_brush::DOC_KEY], before.unknown[vectorcraft_brush::DOC_KEY], "{side}");
            assert_eq!(st.history.undo.len(), steps, "{side}");
        }
        assert_eq!(s.execute("text.replaceFont", &change("from", Value::Null)).unwrap(), json!({"runs": 2}));
        assert_eq!(brush_families(&s), families("Source Sans 3"));
        let back = json!({"from": {"family": "Source Sans 3", "style": false}, "to": {"family": "Inter"}});
        let was = s.set_replaying(true);
        let saved = s.execute("text.replaceFont", &back);
        s.set_replaying(was);
        assert_eq!(saved.unwrap(), json!({"runs": 2}), "a saved step");
        assert_eq!(brush_families(&s), families("Inter"));
    }

    /// Find Font and selection-scoped font changes reach the corner tiles of a brushed type path
    /// whose own appearance adds corners.
    #[test]
    fn find_font_reaches_corner_tiles_of_a_type_path_with_effects() {
        use craft_geom::{Point, SubPath};
        use vectorcraft_brush::PatternBrush;
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let label = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap();
        let tile = s.execute("shape.rectangle", &json!({"x": 10, "y": 8, "width": 20, "height": 16})).unwrap()["id"].as_u64().unwrap();
        let text = s.execute("text.create", &json!({"x": 0, "y": 0, "text": "Text", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
        s.edit("Brush a type path", |d, _| {
            let [mask, side] = [label, tile].map(|id| Node::clone(d.node(NodeId(id)).unwrap()));
            let mut corner = side.clone();
            corner.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            let kind = BrushKind::Pattern(PatternBrush { side, outer_corner: Some(corner), ..Default::default() });
            vectorcraft_brush::append(d, &[Brush { name: "Corners".into(), kind }]);

            let NodeKind::Text(t) = &mut d.node_mut(NodeId(text)).unwrap().kind else { panic!("not type") };
            let points = [Point::new(10.0, 80.0), Point::new(180.0, 80.0)];
            let path = PathData::single(SubPath::polyline(&points, false));
            t.kind = TextKind::OnPath { path, start: 0.0, end: None };
            let mut paint = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
            paint.stroke_mut().unwrap().brush = Some("Corners".into());
            paint.effects.push(Effect { id: "distort.zigZag".into(), params: json!({"size": 8, "ridges": 3, "points": "corner"}), visible: true });
            t.type_path_paint = Some(Box::new(paint));
            Ok(())
        })
        .unwrap();
        s.execute("edit.clear", &json!({"ids": [label, tile]})).unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(text)]);
        let families = ["Inter", "Source Serif 4"].map(|family| (family.to_string(), 1, 1));
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), families);
        let change = json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
        assert_eq!(s.execute("text.replaceFont", &change).unwrap(), json!({"runs": 1}));
        assert_eq!(brush_families(&s), [("Corners".to_string(), "Source Sans 3".to_string())]);
    }

    /// A Pattern brush draws the type in its corner tiles and not the type in its side tile. No stroke draws the
    /// opacity mask of a compound path's member. Find and a change of the selection reach only the drawn type.
    #[test]
    fn find_font_reaches_the_type_in_corner_tiles_and_not_the_masks_of_compound_members() {
        use vectorcraft_brush::{PatternBrush, Scatter};

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = |r: &Value| NodeId(r["id"].as_u64().unwrap());
        let texts = ["Inter", "Source Serif 4", "JetBrains Mono"]
            .map(|font| id(&s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": font})).unwrap()));
        let bars = [10, 14].map(|x| id(&s.execute("shape.rectangle", &json!({"x": x, "y": 80, "width": 20, "height": 10})).unwrap()));
        s.execute("select.set", &json!({"ids": bars.map(|bar| bar.0)})).unwrap();
        let compound = id(&s.execute("object.compoundPath.make", &json!({})).unwrap());
        s.edit("Add brushes", |d, _| {
            let [side, corner, mask] = texts.map(|text| Node::clone(d.node(text).unwrap()));
            let mut shape = Node::clone(d.node(compound).unwrap());
            let member = Arc::make_mut(&mut shape.children_mut().unwrap()[0]);
            member.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            let [side, corner] = [side, corner].map(|text| Node::group(d.alloc_id(), vec![Arc::new(shape.clone()), Arc::new(text)]));
            let brushes = [
                ("Copies", BrushKind::Scatter(Scatter { art: corner.clone(), ..Default::default() })),
                ("Corners", BrushKind::Pattern(PatternBrush { side, outer_corner: Some(corner), ..Default::default() })),
            ];
            vectorcraft_brush::append(d, &brushes.map(|(name, kind)| Brush { name: name.into(), kind }));
            Ok(())
        })
        .unwrap();
        s.execute("edit.clear", &json!({"ids": [texts[0].0, texts[1].0, texts[2].0, compound.0]})).unwrap();

        for name in ["Copies", "Corners"] {
            let square = id(&s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 90, "height": 90})).unwrap());
            s.execute("brush.apply", &json!({"name": name, "ids": [square.0]})).unwrap();
            for (family, drawn) in [("Inter", 0), ("JetBrains Mono", 0), ("Source Serif 4", 1)] {
                assert_eq!(s.execute("select.font", &json!({"family": family})).unwrap()["count"], drawn, "{name}: {family}");
            }
            s.execute("select.set", &json!({"ids": [square.0]})).unwrap();
            assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), [("Source Serif 4".to_string(), 1, 1)], "{name}");
            for (family, runs) in [("Inter", 0), ("JetBrains Mono", 0), ("Source Serif 4", 1)] {
                let change = json!({"from": {"family": family}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
                assert_eq!(s.execute("text.replaceFont", &change).unwrap(), json!({"runs": runs}), "{name}: {family}");
            }
            s.execute("edit.clear", &json!({"ids": [square.0]})).unwrap();
        }
        let families = [
            ("Copies", "JetBrains Mono"),
            ("Copies", "Source Sans 3"),
            ("Corners", "JetBrains Mono"),
            ("Corners", "Inter"),
            ("Corners", "JetBrains Mono"),
            ("Corners", "Source Sans 3"),
        ];
        assert_eq!(brush_families(&s), families.map(|(name, family)| (name.to_string(), family.to_string())));
    }

    /// A brush in the opacity mask of a compound path's member is not drawn, and Find Font doesn't count it for
    /// the member. It counts in the mask of the compound path itself. A text object in either mask counts. The same
    /// holds for a compound path in the art of a symbol or a pattern.
    #[test]
    fn find_font_leaves_out_brushes_in_the_mask_of_a_compound_member() {
        use vectorcraft_brush::Scatter;

        let cases = ["layer", "symbol", "pattern"].into_iter().flat_map(|place| [(place, true), (place, false)]);
        for (place, on_member) in cases {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
            let id = |r: &Value| NodeId(r["id"].as_u64().unwrap());
            let texts = ["Source Serif 4", "JetBrains Mono"]
                .map(|font| id(&s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": font})).unwrap()));
            let bars = [10, 14].map(|x| id(&s.execute("shape.rectangle", &json!({"x": x, "y": 80, "width": 20, "height": 10})).unwrap()));
            s.execute("select.set", &json!({"ids": bars.map(|bar| bar.0)})).unwrap();
            let compound = id(&s.execute("object.compoundPath.make", &json!({})).unwrap());
            let line = id(&s.execute("shape.rectangle", &json!({"x": 10, "y": 80, "width": 20, "height": 10})).unwrap());
            let mut masked = compound;
            s.edit("Add a mask", |d, _| {
                let [in_brush, in_mask] = texts.map(|text| Node::clone(d.node(text).unwrap()));
                let kind = BrushKind::Scatter(Scatter { art: in_brush, ..Default::default() });
                vectorcraft_brush::append(d, &[Brush { name: "Copies".into(), kind }]);
                let mut brushed = Node::clone(d.node(line).unwrap());
                let mut look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
                look.stroke_mut().unwrap().brush = Some("Copies".into());
                brushed.appearance = look.into();
                let art = Node::group(d.alloc_id(), vec![Arc::new(brushed), Arc::new(in_mask)]);
                if on_member {
                    masked = d.node(compound).unwrap().children().unwrap()[0].id;
                }
                d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
                Ok(())
            })
            .unwrap();
            s.execute("edit.clear", &json!({"ids": [texts[0].0, texts[1].0, line.0]})).unwrap();
            // The object that Find selects, and the one whose selection lists the fonts.
            let (shows, selected) = match place {
                "symbol" => {
                    let instance = id(&s.execute("symbol.new", &json!({"name": "Masked", "ids": [compound.0]})).unwrap());
                    (instance, instance)
                }
                "pattern" => {
                    s.execute("object.pattern.make", &json!({"ids": [compound.0], "name": "Masked", "edit": false})).unwrap();
                    s.execute("edit.clear", &json!({"ids": [compound.0]})).unwrap();
                    let square = id(&s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 90, "height": 90})).unwrap());
                    s.edit("Fill with the pattern", |d, _| {
                        let paint = vectorcraft_doc::pattern::pattern_paint("Masked");
                        d.node_mut(square).unwrap().appearance = vectorcraft_doc::Appearance::basic(paint, Paint::None, 0.0).into();
                        Ok(())
                    })
                    .unwrap();
                    (square, square)
                }
                _ => (masked, compound),
            };

            for (family, found) in [("Source Serif 4", !on_member), ("JetBrains Mono", true)] {
                let count = s.execute("select.font", &json!({"family": family})).unwrap()["count"].clone();
                assert_eq!(count, usize::from(found), "{place}, {family}, on a member: {on_member}");
                if found {
                    assert_eq!(s.doc().unwrap().selection.objects, [shows], "{place}, {family}");
                }
                // The selection's own list agrees with what Find selects.
                s.execute("select.set", &json!({"ids": [selected.0]})).unwrap();
                let listed = font_rows(&mut s, json!({"selectionOnly": true})).iter().any(|(name, ..)| name == family);
                assert_eq!(listed, found, "{place}, {family}, on a member: {on_member}");
            }
        }
    }

    /// Find Font and selection-scoped font changes follow a symbol instance to the brush its art uses.
    #[test]
    fn find_font_reaches_a_brush_used_by_a_symbol() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        type_brush(&mut s, "Tags", &["Source Serif 4"]);
        let line = s.execute("shape.line", &json!({"x1": 10, "y1": 50, "x2": 180, "y2": 50})).unwrap()["id"].clone();
        s.execute("brush.apply", &json!({"name": "Tags", "ids": [line]})).unwrap();
        let instance = s.execute("symbol.new", &json!({"name": "Tagged Line", "ids": [line]})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.none", &json!({})).unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(instance)]);
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), [("Source Serif 4".to_string(), 1, 1)]);
        let change = json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
        assert_eq!(s.execute("text.replaceFont", &change).unwrap(), json!({"runs": 1}));
        assert_eq!(brush_families(&s), [("Tags".to_string(), "Source Sans 3".to_string())]);
    }

    /// Find, and a change of the selection, go from a stroke to what it draws of its brush. They leave out the
    /// type in the art of an Art brush, a tile of a Pattern brush that the path, the compound path or the type
    /// frame does not use, the brush of a stroke in the art and the brush of a compound path's member. The
    /// document's list and Change All take them all.
    #[test]
    fn find_font_leaves_out_what_a_stroke_does_not_draw_of_its_brush() {
        use vectorcraft_brush::{ArtBrush, PatternBrush, Scatter};
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        type_brush(&mut s, "Tags", &["Source Serif 4"]);
        let id = |r: &Value| NodeId(r["id"].as_u64().unwrap());
        let tile = id(&s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "JetBrains Mono"})).unwrap());
        s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Tiles", "edit": false})).unwrap();
        let text = id(&s.execute("text.create", &json!({"x": 10, "y": 60, "text": "Ab", "font": "Inter"})).unwrap());
        let bar = id(&s.execute("shape.rectangle", &json!({"x": 10, "y": 80, "width": 20, "height": 10})).unwrap());
        s.edit("Add brushes", |d, _| {
            let [text, bar] = [text, bar].map(|id| Node::clone(d.node(id).unwrap()));
            let (mut filled, mut stroked) = (bar.clone(), bar.clone());
            filled.appearance.fill_mut().unwrap().paint = vectorcraft_doc::pattern::pattern_paint("Tiles");
            stroked.appearance.stroke_mut().unwrap().brush = Some("Tags".into());
            let with_type = Node::group(d.alloc_id(), vec![Arc::new(bar.clone()), Arc::new(text)]);
            let brushes = [
                ("Bent", BrushKind::Art(ArtBrush { art: with_type, ..Default::default() })),
                ("Ends", BrushKind::Pattern(PatternBrush { side: bar, start: Some(filled), ..Default::default() })),
                ("Nested", BrushKind::Scatter(Scatter { art: stroked, ..Default::default() })),
            ];
            vectorcraft_brush::append(d, &brushes.map(|(name, kind)| Brush { name: name.into(), kind }));
            Ok(())
        })
        .unwrap();
        s.execute("edit.clear", &json!({"ids": [tile.0, text.0, bar.0]})).unwrap();
        let mut painted = vec![];
        for (i, name) in ["Bent", "Ends", "Nested"].into_iter().enumerate() {
            let closed = id(&s.execute("shape.rectangle", &json!({"x": 40, "y": 10 + 40 * i, "width": 50, "height": 20})).unwrap());
            s.execute("brush.apply", &json!({"name": name, "ids": [closed.0]})).unwrap();
            painted.push(closed.0);
        }
        let [outer, inner] = [json!({"x": 40, "y": 130, "width": 50, "height": 30}), json!({"x": 50, "y": 135, "width": 20, "height": 10})]
            .map(|params| id(&s.execute("shape.rectangle", &params).unwrap()));
        s.execute("select.set", &json!({"ids": [outer.0, inner.0]})).unwrap();
        let compound = id(&s.execute("object.compoundPath.make", &json!({})).unwrap());
        s.execute("brush.apply", &json!({"name": "Ends", "ids": [compound.0]})).unwrap();
        painted.push(compound.0);
        // The compound path's own stroke draws its members, and not the strokes that they keep.
        s.edit("Brush a member", |d, _| {
            let member = Arc::make_mut(&mut d.node_mut(compound).unwrap().children_mut().unwrap()[0]);
            let look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
            member.appearance = look.into();
            member.appearance.stroke_mut().unwrap().brush = Some("Tags".into());
            Ok(())
        })
        .unwrap();

        let area = json!({"x": 110, "y": 50, "text": "Frame", "font": "Source Sans 3", "area": {"width": 80, "height": 60}});
        let frame = id(&s.execute("text.create", &area).unwrap());
        s.edit("Brush the type frame", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(frame).unwrap().kind else { panic!("not type") };
            let mut paint = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
            paint.stroke_mut().unwrap().brush = Some("Ends".into());
            // A hidden effect leaves the frame as it is.
            paint.effects.push(Effect { id: "distort.zigZag".into(), params: json!({}), visible: false });
            t.type_path_paint = Some(Box::new(paint));
            Ok(())
        })
        .unwrap();
        let open = id(&s.execute("shape.line", &json!({"x1": 120, "y1": 10, "x2": 180, "y2": 10})).unwrap());
        s.execute("brush.apply", &json!({"name": "Ends", "ids": [open.0]})).unwrap();

        for (family, shown) in [("Inter", vec![]), ("JetBrains Mono", vec![open]), ("Source Serif 4", vec![])] {
            assert_eq!(s.execute("select.font", &json!({"family": family})).unwrap()["count"], shown.len(), "{family}");
            assert_eq!(s.doc().unwrap().selection.objects, shown, "{family}");
        }
        s.execute("select.set", &json!({"ids": painted})).unwrap();
        let none: [(String, u64, u64); 0] = [];
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), none);
        let change = |selection_only: bool| json!({"from": {"family": "Inter"}, "to": {"family": "Source Sans 3"}, "selectionOnly": selection_only});
        assert_eq!(s.execute("text.replaceFont", &change(true)).unwrap(), json!({"runs": 0}));
        painted.push(open.0);
        s.execute("select.set", &json!({"ids": painted})).unwrap();
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), [("JetBrains Mono".to_string(), 1, 1)]);

        let all = ["Inter", "JetBrains Mono", "Source Sans 3", "Source Serif 4"].map(|family| (family.to_string(), 1, 1));
        assert_eq!(font_rows(&mut s, json!({})), all);
        assert_eq!(s.execute("text.replaceFont", &change(false)).unwrap(), json!({"runs": 1}));
        let families = [("Tags", "Source Serif 4"), ("Bent", "Source Sans 3")].map(|(name, family)| (name.to_string(), family.to_string()));
        assert_eq!(brush_families(&s), families);
    }

    /// The font families of the first runs of the text in the art of the document's graph designs.
    fn design_families(s: &Session) -> Vec<String> {
        let mut out = vec![];
        for g in &s.doc().unwrap().doc.graph_designs {
            art_texts(&g.art, true, &mut out);
        }
        out.iter().map(|(_, t, _)| t.runs[0].style.font_family.clone()).collect()
    }

    /// A graph design named "Tag" with no object of it left on the layers: a rectangle with two texts
    /// in the missing font "Design Only Family", the second one hidden.
    fn tag_design(s: &mut Session) {
        let mut ids = vec![s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone()];
        for y in [20, 40] {
            let p = json!({"x": 5, "y": y, "text": "Tag", "font": "Design Only Family"});
            ids.push(s.execute("text.create", &p).unwrap()["id"].clone());
        }
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("graph.design", &json!({"new": "Tag"})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        s.edit("Hide", |d, _| {
            let art = Arc::make_mut(&mut d.graph_designs[0].art);
            Arc::make_mut(&mut art.children_mut().unwrap()[2]).visible = false;
            Ok(())
        })
        .unwrap();
    }

    /// The number of a paragraph that holds a tab alone is drawn in the tab's part of its composite font, so
    /// exports and the lists of used fonts name that part's missing font. Without a number nothing is drawn.
    #[test]
    fn the_marker_of_a_lone_tab_counts_as_drawn_in_its_part_of_a_composite_font() {
        use vectorcraft_doc::text::{NumberStyle, ParaList};

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let id = NodeId(s.execute("text.create", &json!({"x": 20, "y": 50, "text": "Tab"})).unwrap()["id"].as_u64().unwrap());
        let lost = "Marker Family 16890";
        let mut font = vectorcraft_doc::CompositeFont::new("Marker Parts 16890", "Source Sans 3", "Regular");
        font.parts.roman.font = lost.into();
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.composite_fonts.push(font.clone());
        for numbered in [false, true] {
            let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("the type") };
            t.runs = vec![TextRun::new("\t", CharStyle { font_family: font.name.clone(), font_style: "Regular".into(), ..Default::default() })];
            t.para.list = numbered.then(|| ParaList::numbered(NumberStyle::Arabic));
            let _fonts = vectorcraft_text::FontDb::global().lend_composite_fonts(std::slice::from_ref(&font));
            let warned = export_font_warnings(d, &d.layers, None, HiddenArtwork::Omitted).iter().any(|w| w.contains(lost));
            assert_eq!(warned, numbered, "the export's warning, numbered: {numbered}");
            assert_eq!(used_fonts(d).iter().any(|(family, ..)| family == lost), numbered, "the used fonts, numbered: {numbered}");
        }
    }

    /// A font used only in a graph design is a missing font, a font of the document and one of
    /// Document Info's fonts. Find selects nothing for it, and a Change with nothing selected leaves
    /// the design as it is. Change All changes its open type and counts its hidden type as skipped.
    #[test]
    fn find_font_reaches_the_type_in_graph_designs() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        tag_design(&mut s);
        let missing = |s: &mut Session| -> Vec<(String, String)> {
            let r = s.execute("text.missingFonts", &json!({})).unwrap();
            let name = |v: &Value| v.as_str().unwrap().to_string();
            r["fonts"].as_array().unwrap().iter().map(|f| (name(&f["family"]), name(&f["status"]))).collect()
        };
        let lost = [("Design Only Family".to_string(), "missing".to_string())];
        assert_eq!(missing(&mut s), lost);
        // Package reads the fonts of a placed file with `art_fonts`: its designs draw nothing there.
        assert!(art_fonts(&s.doc().unwrap().doc, &[]).is_empty());
        assert_eq!(font_rows(&mut s, json!({})), [("Design Only Family".to_string(), 2, 2)]);
        let info = s.execute("document.info", &json!({"category": "fonts"})).unwrap();
        assert_eq!(info["fontUses"], json!([{"font": "Design Only Family Regular", "type": "unknown", "uses": 2}]));
        assert_eq!(s.execute("select.font", &json!({"family": "Design Only Family"})).unwrap()["count"], 0);
        assert!(font_rows(&mut s, json!({"selectionOnly": true})).is_empty());

        let steps = |s: &Session| s.doc().unwrap().history.undo.len();
        let before = steps(&s);
        let change =
            |selection_only: bool| json!({"from": {"family": "Design Only Family"}, "to": {"family": "Inter"}, "selectionOnly": selection_only});
        assert_eq!(s.execute("text.replaceFont", &change(true)).unwrap(), json!({"runs": 0}));
        assert_eq!(steps(&s), before);
        let r = s.execute("text.replaceFont", &change(false)).unwrap();
        assert_eq!(r, json!({"runs": 1, "skipped": 1, "warning": REPLACE_SKIPPED, "warningDetails": [REPLACE_SKIPPED]}));
        assert_eq!(steps(&s), before + 1);
        assert_eq!(design_families(&s), ["Inter", "Design Only Family"]);
        // Only the hidden type is left, so a second Change All changes nothing.
        assert_eq!(s.execute("text.replaceFont", &change(false)).unwrap()["runs"], 0);
        assert_eq!(steps(&s), before + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(design_families(&s), ["Design Only Family", "Design Only Family"]);

        // Replace Missing Fonts takes hidden type too.
        assert_eq!(s.execute("addon.cleanup.replaceFonts", &json!({"font": "Inter"})).unwrap()["runs"], 2);
        assert_eq!(design_families(&s), ["Inter", "Inter"]);
        assert!(missing(&mut s).is_empty());
    }

    /// After Change All, a graph drawn again with a design keeps the new font. A Change of the
    /// selected graph changes the marks it drew and leaves the design in its font.
    #[test]
    fn a_graph_drawn_again_after_change_all_keeps_the_new_font_of_its_design() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        tag_design(&mut s);
        let p = json!({"type": "column", "x": 100, "y": 100, "width": 200, "height": 200, "series": ["A"], "rows": [[3], [5]]});
        let id = s.execute("graph.create", &p).unwrap()["id"].clone();
        s.execute("graph.column", &json!({"id": id, "design": "Tag", "columnType": "uniform"})).unwrap();
        // The families of the open type in the graph's marks, without the graph's own labels.
        let marks = |s: &Session| {
            let mut texts = vec![];
            art_texts(s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap(), true, &mut texts);
            let tags = texts.into_iter().filter(|(_, t, open)| *open && t.plain_text() == "Tag");
            tags.map(|(_, t, _)| t.runs[0].style.font_family.clone()).collect::<BTreeSet<_>>()
        };
        let only = |family: &str| BTreeSet::from([family.to_string()]);
        assert_eq!(marks(&s), only("Design Only Family"), "the graph draws the design's type");
        let change =
            |selection_only: bool| json!({"from": {"family": "Design Only Family"}, "to": {"family": "Inter"}, "selectionOnly": selection_only});
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("text.replaceFont", &change(true)).unwrap();
        assert_eq!(marks(&s), only("Inter"));
        assert_eq!(design_families(&s)[0], "Design Only Family");
        s.execute("edit.undo", &json!({})).unwrap();

        s.execute("text.replaceFont", &change(false)).unwrap();
        assert_eq!(marks(&s), only("Inter"));
        assert_eq!(design_families(&s)[0], "Inter");
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("graph.setType", &json!({"id": id, "columnWidth": 40})).unwrap();
        assert_eq!(marks(&s), only("Inter"), "drawn again from the design");
    }

    /// A pattern whose art holds a symbol instance, painting objects inside and outside a symbol:
    /// Find Font lists each pattern's and symbol's type once and reaches the symbol's type through
    /// the pattern.
    #[test]
    fn find_font_reaches_symbols_through_patterns() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let inter = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "In", "font": "Inter"})).unwrap()["id"].clone();
        s.execute("symbol.new", &json!({"name": "Mark", "ids": [inter]})).unwrap();
        let instance = s.doc().unwrap().selection.objects[0].0;
        let serif = s.execute("text.create", &json!({"x": 10, "y": 60, "text": "Se", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap();
        let tile = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 80})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.pattern.make", &json!({"ids": [tile, serif, instance], "name": "Loop", "edit": false})).unwrap();
        s.execute("select.set", &json!({"ids": [tile, serif, instance]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        // Another object paints with the pattern too: its type is still read once.
        let other = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Loop", "ids": [other]})).unwrap();
        s.execute("symbol.new", &json!({"name": "Outer", "ids": [other]})).unwrap();
        let outer = s.doc().unwrap().selection.objects[0];
        let painted = s.execute("shape.rectangle", &json!({"x": 0, "y": 100, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Loop", "ids": [painted]})).unwrap();
        let both = [("Inter".to_string(), 1, 1), ("Source Serif 4".to_string(), 1, 1)];
        assert_eq!(font_rows(&mut s, json!({})), both);
        s.execute("select.set", &json!({"ids": [painted]})).unwrap();
        assert_eq!(font_rows(&mut s, json!({"selectionOnly": true})), both);
        // Find reaches the symbol's type through the pattern, and through a symbol whose art paints
        // with the pattern.
        assert_eq!(s.execute("select.font", &json!({"family": "Inter"})).unwrap()["count"], 2);
        assert_eq!(s.doc().unwrap().selection.objects, [outer, NodeId(painted)]);
        s.execute("select.set", &json!({"ids": [painted]})).unwrap();
        let r =
            s.execute("text.replaceFont", &json!({"from": {"family": "Inter"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true})).unwrap();
        assert_eq!(r, json!({"runs": 1}));
        assert_eq!(symbol_texts(&s.doc().unwrap().doc, None)[0].0.runs[0].style.font_family, "Source Sans 3");
    }

    /// The type of a dynamic symbol counts once when an instance has a replaced nested symbol, and a
    /// selection-only Change of that instance changes the symbol's type, which the instance draws.
    #[test]
    fn find_font_counts_the_type_of_a_changed_dynamic_instance_once() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let [_, dot] = [("Star", 10), ("Dot", 60)].map(|(name, x)| {
            let r = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
            s.execute("symbol.new", &json!({"name": name, "ids": [r]})).unwrap()["id"].clone()
        });
        let t = s.execute("text.create", &json!({"x": 110, "y": 20, "text": "Ab", "font": "Source Serif 4"})).unwrap()["id"].clone();
        let card = s.execute("symbol.new", &json!({"name": "Card", "ids": [dot, t], "type": "dynamic"})).unwrap()["id"].clone();
        s.execute("symbol.replace", &json!({"name": "Star", "ids": [card], "path": [0]})).unwrap();
        s.execute("select.set", &json!({"ids": [card]})).unwrap();
        for p in [json!({}), json!({"selectionOnly": true})] {
            assert_eq!(font_rows(&mut s, p), [("Source Serif 4".to_string(), 1, 1)]);
        }
        let r =
            s.execute("text.replaceFont", &json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Inter"}, "selectionOnly": true})).unwrap();
        assert_eq!(r, json!({"runs": 1}));
        let mut texts = vec![];
        for sym in &s.doc().unwrap().doc.symbols {
            art_texts(&sym.art, true, &mut texts);
        }
        let families: Vec<&str> = texts.iter().map(|(_, t, _)| t.runs[0].style.font_family.as_str()).collect();
        assert_eq!(families, ["Inter", "Inter"], "the symbol's type and the type the instance draws");
    }

    /// A pattern in a fill whose opacity is 0 paints nothing: Find doesn't select the object for
    /// the pattern's type, a selection-only Change leaves that type in its font, and Print doesn't
    /// count its font.
    #[test]
    fn find_font_skips_patterns_at_an_opacity_of_0() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let t = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.pattern.make", &json!({"ids": [t], "name": "Dots", "edit": false})).unwrap();
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let painted = s.execute("shape.rectangle", &json!({"x": 0, "y": 20, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Dots", "ids": [painted]})).unwrap();
        let printed = |s: &Session| {
            let d = &s.doc().unwrap().doc;
            printed_art(d, &d.layers, &[Rect::new(-1000.0, -1000.0, 1000.0, 1000.0)], None, false)
                .fonts
                .into_iter()
                .map(|(family, ..)| family)
                .collect::<Vec<_>>()
        };
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 1);
        assert_eq!(printed(&s), ["Source Serif 4"]);
        s.edit("Clear the fill", |d, _| {
            for it in d.node_mut(NodeId(painted)).unwrap().appearance.items.iter_mut() {
                if let AppearanceItem::Fill(f) = it {
                    f.opacity = 0.0;
                }
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 0);
        assert!(printed(&s).is_empty(), "{:?}", printed(&s));
        s.execute("select.set", &json!({"ids": [painted]})).unwrap();
        let r = s
            .execute("text.replaceFont", &json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true}))
            .unwrap();
        assert_eq!(r, json!({"runs": 0}));
        assert_eq!(pattern_families(&s, "Dots"), ["Source Serif 4"]);
    }

    /// A check of many objects that draw with a brush of the document reads the brush library once.
    #[test]
    fn a_check_of_many_brushed_objects_reads_the_brush_library_once() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let label = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "Source Serif 4"})).unwrap()["id"].clone();
        s.execute("brush.new", &json!({"type": "scatter", "name": "Words", "ids": [label]})).unwrap();
        s.execute("edit.clear", &json!({"ids": [label]})).unwrap();
        let rectangle = |i: i32| json!({"x": 10 + i, "y": 10, "width": 200, "height": 100});
        let shapes: Vec<_> = (0..50).map(|i| s.execute("shape.rectangle", &rectangle(i)).unwrap()["id"].clone()).collect();
        s.execute("brush.apply", &json!({"name": "Words", "ids": shapes})).unwrap();
        let d = &s.doc().unwrap().doc;
        let before = vectorcraft_brush::library_reads();
        let printed = printed_art(d, &d.layers, &[Rect::new(0.0, 0.0, 300.0, 200.0)], None, false);
        assert_eq!(vectorcraft_brush::library_reads() - before, 1);
        assert_eq!(printed.fonts.into_iter().map(|(family, ..)| family).collect::<Vec<_>>(), ["Source Serif 4"]);
    }

    #[test]
    fn print_follows_patterns_painted_by_the_type_frame() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let tile = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "Source Serif 4"})).unwrap()["id"].clone();
        s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Letter Tile", "edit": false})).unwrap();
        s.execute("select.set", &json!({"ids": [tile]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let frame = s.execute("text.create", &json!({"x": 20, "y": 50, "text": "Text", "area": {"width": 80, "height": 60}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let tile_paints = |fill, stroke| {
            let pattern = || vectorcraft_doc::pattern::pattern_paint("Letter Tile");
            vectorcraft_doc::Appearance::basic(if fill { pattern() } else { Paint::None }, if stroke { pattern() } else { Paint::None }, 2.0)
        };
        for (fill, stroke) in [(true, false), (false, true), (false, false)] {
            s.edit("Paint the type frame", |d, _| {
                let NodeKind::Text(t) = &mut d.node_mut(NodeId(frame)).unwrap().kind else { panic!("not type") };
                t.type_path_paint = Some(Box::new(tile_paints(fill, stroke)));
                Ok(())
            })
            .unwrap();
            let d = &s.doc().unwrap().doc;
            let report = printed_art(d, &d.layers, &[Rect::new(0.0, 0.0, 200.0, 200.0)], None, false);
            assert_eq!(report.fonts.iter().any(|(family, ..)| family == "Source Serif 4"), fill || stroke);
        }
    }

    /// Characters of area type that don't fit its frame paint nothing: their pattern's type isn't
    /// found through them until they are drawn.
    #[test]
    fn find_font_skips_patterns_of_overset_characters() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let t = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.pattern.make", &json!({"ids": [t], "name": "Dots", "edit": false})).unwrap();
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let area = s
            .execute(
                "text.create",
                &json!({"x": 10, "y": 60, "text": "A\nB", "font": "Source Sans 3", "size": 20, "area": {"width": 100, "height": 40}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        s.execute("text.setRangeStyle", &json!({"id": area, "start": 2, "end": 3, "font": "Inter"})).unwrap();
        let paint_run = |s: &mut Session, letter: &'static str| {
            s.edit("Paint a run with the pattern", |d, _| {
                if let Some(NodeKind::Text(t)) = d.node_mut(NodeId(area)).map(|n| &mut n.kind) {
                    for r in t.runs.iter_mut().filter(|r| r.text.contains(letter)) {
                        r.style.fill = Paint::Pattern { pattern: "Dots".into(), xf: Default::default() };
                    }
                }
                Ok(())
            })
            .unwrap();
        };
        paint_run(&mut s, "B");
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text(&s.doc().unwrap().doc, NodeId(area)).unwrap());
        assert!(laid.overflow, "the second line doesn't fit the frame");
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 0);
        paint_run(&mut s, "A");
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 1);
    }

    /// An inline graphic that doesn't fit its area type draws nothing, and neither does an inline
    /// graphic named on a run of other characters: Find doesn't select the text for its symbol.
    #[test]
    fn find_font_skips_undrawn_inline_graphics() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let t = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.pattern.make", &json!({"ids": [t], "name": "Dots", "edit": false})).unwrap();
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let mark = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Se", "font": "Inter"})).unwrap()["id"].clone();
        s.execute("symbol.new", &json!({"name": "Mark", "ids": [mark]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let area = s
            .execute(
                "text.create",
                &json!({"x": 10, "y": 60, "text": "A\nB", "font": "Source Sans 3", "size": 20, "area": {"width": 100, "height": 40}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        s.execute("text.insertInline", &json!({"id": area, "at": 3, "symbol": "Mark"})).unwrap();
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text(&s.doc().unwrap().doc, NodeId(area)).unwrap());
        assert!(laid.overflow && laid.inlines.is_empty(), "the inline graphic doesn't fit the frame");
        assert_eq!(s.execute("select.font", &json!({"family": "Inter"})).unwrap()["count"], 0);
        let point = s.execute("text.create", &json!({"x": 10, "y": 140, "text": "Hi", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.insertInline", &json!({"id": point, "at": 0, "symbol": "Mark"})).unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "Inter"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(point)]);
        // A run that names an inline graphic but holds other characters is laid out as those
        // characters: its fill paints them, and it draws no symbol.
        let plain = s.execute("text.create", &json!({"x": 10, "y": 180, "text": "Ok", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
        let art = text(&s.doc().unwrap().doc, NodeId(point)).unwrap().runs.iter().find_map(|r| r.inline.clone()).unwrap();
        s.edit("Name an inline graphic on plain characters", |d, _| {
            if let Some(NodeKind::Text(t)) = d.node_mut(NodeId(plain)).map(|n| &mut n.kind) {
                for r in &mut t.runs {
                    r.inline = Some(art.clone());
                    r.style.fill = Paint::Pattern { pattern: "Dots".into(), xf: Default::default() };
                }
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(plain)]);
        assert_eq!(s.execute("select.font", &json!({"family": "Inter"})).unwrap()["count"], 1);
        assert_eq!(s.doc().unwrap().selection.objects, [NodeId(point)]);
    }

    /// The characters of an inline graphic draw no glyph: their pattern fill paints only their
    /// underline, strikethrough or ruby reading. Without one, Find doesn't select the text for the
    /// pattern's type and Print doesn't count its font.
    #[test]
    fn find_font_skips_patterns_of_undecorated_inline_graphics() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let t = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Ab", "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.pattern.make", &json!({"ids": [t], "name": "Dots", "edit": false})).unwrap();
        s.execute("select.set", &json!({"ids": [t]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let mark = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        s.execute("symbol.new", &json!({"name": "Mark", "ids": [mark]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let point = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Hi", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.insertInline", &json!({"id": point, "at": 1, "symbol": "Mark"})).unwrap();
        let style = |s: &mut Session, f: &dyn Fn(&mut TextObject)| {
            s.edit("Style the inline graphic", |d, _| {
                if let Some(NodeKind::Text(t)) = d.node_mut(NodeId(point)).map(|n| &mut n.kind) {
                    f(t);
                }
                Ok(())
            })
            .unwrap();
        };
        let found = |s: &mut Session| s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"].as_u64();
        let printed = |s: &Session| {
            let d = &s.doc().unwrap().doc;
            printed_art(d, &d.layers, &[Rect::new(-1000.0, -1000.0, 1000.0, 1000.0)], None, false)
                .fonts
                .into_iter()
                .map(|(family, ..)| family)
                .collect::<Vec<_>>()
        };
        style(&mut s, &|t| {
            for r in t.runs.iter_mut().filter(|r| r.inline.is_some()) {
                r.style.fill = Paint::Pattern { pattern: "Dots".into(), xf: Default::default() };
            }
        });
        assert_eq!(found(&mut s), Some(0));
        assert_eq!(printed(&s), ["Source Sans 3"]);
        // An underline paints with the pattern.
        style(&mut s, &|t| t.runs.iter_mut().filter(|r| r.inline.is_some()).for_each(|r| r.style.underline = true));
        assert_eq!(found(&mut s), Some(1));
        assert_eq!(printed(&s), ["Source Sans 3", "Source Serif 4"]);
        // Vertical type draws no underline.
        style(&mut s, &|t| t.vertical = true);
        assert_eq!(found(&mut s), Some(0));
        // A ruby reading that starts over the character before the inline graphic draws with that
        // character's paint.
        style(&mut s, &|t| {
            assert!(t.runs[1].inline.is_some(), "the inline graphic is the second run");
            t.ruby.push(vectorcraft_doc::RubySpan {
                start: 0,
                end: t.runs[0].text.len() + t.runs[1].text.len(),
                text: "x".into(),
                position: Default::default(),
                align: Default::default(),
                size_percent: 50.0,
                overhang: true,
            });
        });
        assert_eq!(found(&mut s), Some(0));
        // A ruby reading that starts over the inline graphic paints with the pattern.
        style(&mut s, &|t| t.ruby[0].start = t.runs[0].text.len());
        assert_eq!(found(&mut s), Some(1));
    }

    /// Text whose inline graphic draws a symbol shows the symbol's type: Find selects that text
    /// and the objects painted with a pattern whose art holds it, and a selection-only Change
    /// changes the symbol's type.
    #[test]
    fn find_font_reaches_symbols_through_inline_graphics() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let serif = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Se", "font": "Source Serif 4"})).unwrap()["id"].clone();
        s.execute("symbol.new", &json!({"name": "Mark", "ids": [serif]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let inline = |s: &mut Session, y: i32| {
            let id = s.execute("text.create", &json!({"x": 10, "y": y, "text": "In", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
            s.execute("text.insertInline", &json!({"id": id, "at": 0, "symbol": "Mark"})).unwrap();
            id
        };
        let listed = inline(&mut s, 60);
        let tiled = inline(&mut s, 100);
        s.execute("object.pattern.make", &json!({"ids": [tiled], "name": "Loop", "edit": false})).unwrap();
        s.execute("select.set", &json!({"ids": [tiled]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let painted = s.execute("shape.rectangle", &json!({"x": 0, "y": 140, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Loop", "ids": [painted]})).unwrap();
        let mut instances = 0;
        s.doc().unwrap().doc.walk(|n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
        assert_eq!(instances, 0, "the symbol is drawn only by inline graphics");
        assert_eq!(s.execute("select.font", &json!({"family": "Source Serif 4"})).unwrap()["count"], 2);
        let mut selected = s.doc().unwrap().selection.objects.clone();
        selected.sort();
        assert_eq!(selected, [NodeId(listed), NodeId(painted)]);
        s.execute("select.set", &json!({"ids": [painted]})).unwrap();
        let rows = font_rows(&mut s, json!({"selectionOnly": true}));
        assert_eq!(rows, [("Inter".to_string(), 2, 1), ("Source Serif 4".to_string(), 1, 1)]);
        let r = s
            .execute("text.replaceFont", &json!({"from": {"family": "Source Serif 4"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true}))
            .unwrap();
        assert_eq!(r, json!({"runs": 1}));
        assert_eq!(symbol_texts(&s.doc().unwrap().doc, None)[0].0.runs[0].style.font_family, "Source Sans 3");
    }

    /// Refresh Font List lays out again the type in opacity masks and in the art of symbols and
    /// patterns, as it does the type on the layers, and the inline graphics of the type on the
    /// layers follow the symbols' type as laid out again.
    #[test]
    fn rescanning_fonts_refreshes_the_bounds_of_type_in_art() {
        if !crate::tests::in_own_process("cmd::fonts::tests::rescanning_fonts_refreshes_the_bounds_of_type_in_art") {
            return;
        }
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let owner = s.execute("shape.rectangle", &json!({"x": 0, "y": 20, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let masked = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Mask", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
        mask_with(&mut s, owner, masked);
        let tiled = s.execute("text.create", &json!({"x": 10, "y": 60, "text": "Tile", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.pattern.make", &json!({"ids": [tiled], "name": "Dots", "edit": false})).unwrap();
        s.execute("select.set", &json!({"ids": [tiled]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let stale = Rect::new(0.0, 0.0, 1.0, 1.0);
        s.edit("Make the bounds stale", |d, _| {
            edit_art_texts_of(d, &|_| true, &mut |t| t.cached_bounds = Some(stale));
            Ok(())
        })
        .unwrap();
        let no_brushes = StoredArt::default();
        let bounds = |s: &Session| art_texts_of(&s.doc().unwrap().doc, &no_brushes).iter().map(|(_, t, _)| t.cached_bounds).collect::<Vec<_>>();
        assert_eq!(bounds(&s), [Some(stale), Some(stale)]);
        s.execute("text.rescanFonts", &json!({})).unwrap();
        let after = bounds(&s);
        assert_eq!(after.len(), 2);
        assert!(after.iter().all(|b| b.is_some_and(|b| b != stale && b.width() > 1.0)), "{after:?}");
        let marked = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Se", "font": "Inter"})).unwrap()["id"].clone();
        s.execute("symbol.new", &json!({"name": "Mark", "ids": [marked]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let line = s.execute("text.create", &json!({"x": 10, "y": 140, "text": "In", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.insertInline", &json!({"id": line, "at": 0, "symbol": "Mark"})).unwrap();
        s.edit("Make the bounds stale", |d, _| {
            edit_art_texts_of(d, &|_| true, &mut |t| t.cached_bounds = Some(stale));
            d.resolve_inline_art();
            Ok(())
        })
        .unwrap();
        let resolved = |s: &Session| {
            let d = &s.doc().unwrap().doc;
            matches!(d.inline_resolved(text(d, NodeId(line)).unwrap()), std::borrow::Cow::Borrowed(_))
        };
        assert!(resolved(&s), "the inline graphic took the stale bounds");
        s.execute("text.rescanFonts", &json!({})).unwrap();
        assert!(resolved(&s), "the inline graphic follows the symbol's type laid out again");
        // So does an inline graphic in the art of another symbol.
        let held = s.execute("text.create", &json!({"x": 10, "y": 180, "text": "Out", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.insertInline", &json!({"id": held, "at": 0, "symbol": "Mark"})).unwrap();
        s.execute("symbol.new", &json!({"name": "Outer", "ids": [held]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        s.edit("Make the bounds stale", |d, _| {
            edit_art_texts_of(d, &|_| true, &mut |t| t.cached_bounds = Some(stale));
            Ok(())
        })
        .unwrap();
        let shrunk = s.doc().unwrap().doc.symbol_art_bounds("Mark");
        s.edit("Take the stale bounds", |d, _| {
            edit_art_texts_of(d, &|_| true, &mut |t| {
                for a in t.runs.iter_mut().filter_map(|r| r.inline.as_mut()) {
                    a.bounds = shrunk;
                }
            });
            Ok(())
        })
        .unwrap();
        let nested = |s: &Session| {
            let d = &s.doc().unwrap().doc;
            let texts = art_texts_of(d, &no_brushes);
            texts.iter().flat_map(|(_, t, _)| t.runs.iter().filter_map(|r| r.inline.as_ref().map(|a| a.bounds))).collect::<Vec<_>>()
        };
        assert_eq!(nested(&s), [shrunk]);
        s.execute("text.rescanFonts", &json!({})).unwrap();
        let mark = s.doc().unwrap().doc.symbol_art_bounds("Mark");
        assert_ne!(mark, shrunk);
        assert_eq!(nested(&s), [mark], "the inline graphic in the art of Outer follows Mark's type laid out again");
    }

    /// The font family of text object `id`'s first run.
    fn text_family(s: &Session, id: u64) -> String {
        text(&s.doc().unwrap().doc, NodeId(id)).unwrap().runs[0].style.font_family.clone()
    }
}

#[cfg(test)]
mod open_tests {
    #[cfg(target_os = "linux")]
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn substitution_warnings_name_the_resolved_face_without_replacing_the_source() {
        use kurbo::Shape;
        use vectorcraft_doc::CharStyle;
        use vectorcraft_text::{FALLBACK_FAMILY, FileFontInfo, FileGlyph, FontDb, FontMatch, build_file_font};

        let db = FontDb::with_font_dirs(vec![]);
        for (family, style) in [("Liberation Sans", "Regular"), ("Liberation Sans", "Bold"), ("Warning Style Control", "Regular")] {
            let info = FileFontInfo { family: family.into(), style: style.into(), ..Default::default() };
            let glyph = FileGlyph { ch: 'x', outline: Rect::new(0.0, 0.0, 500.0, 700.0).to_path(0.1), advance: 600.0 };
            assert_eq!(db.add_font(build_file_font(&info, &[glyph]).unwrap()), 1);
        }
        for (written, drawn) in [("are drawn", "is drawn"), ("were written", "was drawn")] {
            for style in ["Regular", "Bold"] {
                let t = TextObject::point(
                    kurbo::Point::ZERO,
                    "x",
                    CharStyle { font_family: "Arial".into(), font_style: style.into(), ..Default::default() },
                );
                let (face, status) = db.resolve("Arial", style).unwrap();
                assert_eq!((face.family.as_str(), face.style.as_str(), status), ("Liberation Sans", style, FontMatch::Missing));
                let warning = substitution_warnings(&db, BTreeSet::from([font_of(&t.runs[0].style)]), (written, drawn)).join("; ");
                assert!(warning.contains(&format!("{written} in the fallback font, Liberation Sans {style}: Arial")), "{warning}");
                assert!(!warning.contains(FALLBACK_FAMILY), "{warning}");
                assert_eq!(t.runs[0].style.font_family, "Arial");
                let saved: TextObject = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
                assert_eq!(font_of(&saved.runs[0].style), ("Arial".into(), style.into(), None));
                let (face, status) = db.resolve(&saved.runs[0].style.font_family, &saved.runs[0].style.font_style).unwrap();
                assert_eq!((face.family.as_str(), face.style.as_str(), status), ("Liberation Sans", style, FontMatch::Missing));
            }
            let fallback = BTreeSet::from([("No Such Warning Family".into(), "Regular".into(), None)]);
            let (face, status) = db.resolve("No Such Warning Family", "Regular").unwrap();
            assert_eq!((face.family.as_str(), status), (FALLBACK_FAMILY, FontMatch::Missing));
            let [warning] = &substitution_warnings(&db, fallback.clone(), (written, drawn))[..] else { panic!("one warning") };
            assert!(
                warning.contains(&format!("{written} in the fallback font, {FALLBACK_FAMILY} {}: No Such Warning Family", face.style)),
                "{warning}"
            );
            let style = BTreeSet::from([("Warning Style Control".into(), "Bold".into(), None)]);
            // A missing family and a missing style are two warnings.
            let both = substitution_warnings(&db, fallback.into_iter().chain(style.clone()).collect(), (written, drawn));
            assert_eq!(both, [warning.clone(), substitution_warnings(&db, style.clone(), (written, drawn)).join("; ")]);
            assert_eq!(
                substitution_warnings(&db, style, (written, drawn)),
                [format!(
                    "font styles that aren't available {written} in the closest style: Warning Style Control Bold {drawn} in Warning Style Control Regular (pick a style the family has)"
                )]
            );
            let exact = BTreeSet::from([("Warning Style Control".into(), "Regular".into(), None)]);
            assert_eq!(substitution_warnings(&db, exact, (written, drawn)), Vec::<String>::new());
        }
    }
}

#[cfg(test)]
mod dirty_tests {
    use super::*;

    /// The walk Print and the exports make over 300 instances with drop shadows, among 2,000
    /// symbols, reads the symbol list once to find their symbols.
    #[test]
    fn printed_type_reads_the_symbol_list_once() {
        let mut d = Document::new(200.0, 200.0);
        for i in 0..2000 {
            let art = Node::path(
                d.alloc_id(),
                craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)),
                vectorcraft_doc::Appearance::basic(Paint::None, Paint::None, 0.0),
            );
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: format!("Filler {i}"), art: Arc::new(art) });
        }
        let art = Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)),
            vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0),
        );
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
        let l = d.layers[0].id;
        for i in 0..300 {
            let xf = craft_geom::Affine::translate((f64::from(i % 20) * 10.0, f64::from(i / 20) * 10.0));
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf });
            n.appearance.effects.push(vectorcraft_doc::Effect {
                id: "stylize.dropShadow".into(),
                params: json!({"x": 1, "y": 1, "blur": 0}),
                visible: true,
            });
            d.insert(Some(l), usize::MAX, n).unwrap();
        }
        let before = vectorcraft_doc::symbols_read();
        printed_art(&d, &d.layers, &[Rect::new(0.0, 0.0, 100.0, 100.0)], None, false);
        let read = vectorcraft_doc::symbols_read() - before;
        assert!(read <= d.symbols.len(), "{read} symbols read, {} in the document", d.symbols.len());
    }

    /// A sheet beside a group prints it when the group's shadows fall on the sheet, and not when they
    /// fall away from it. A second shadow is cast by the first one too.
    #[test]
    fn a_shadow_prints_only_on_the_side_it_falls() {
        let cases: [(&[(i32, i32)], bool); 4] =
            [(&[(-20, 0)], true), (&[(20, 0)], false), (&[(-2, 2), (-2, -2)], true), (&[(-1, 2), (-1, -2)], false)];
        for (shadows, prints) in cases {
            let mut d = Document::new(100.0, 80.0);
            let shape = craft_geom::shapes::rectangle(Rect::new(63.0, 5.0, 97.0, 75.0));
            let fill = vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
            let member = Node::path(d.alloc_id(), shape, fill);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
            for (x, y) in shadows {
                let params = json!({"x": x, "y": y, "blur": 0});
                group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
            }
            let id = group.id;
            d.insert(Some(d.layers[0].id), 0, group).unwrap();
            let printed = printed_art(&d, &d.layers, &[Rect::new(0.0, 0.0, 60.0, 50.0)], None, false);
            assert_eq!(printed.objects.ids.contains(&id), prints, "{shadows:?}");
        }
    }

    #[test]
    fn sparse_knockout_regions_skip_unrelated_lower_objects() {
        let grid: Vec<_> =
            (0..100).flat_map(|x| (0..100).map(move |y| Rect::from_origin_size((2.0 * f64::from(x), 2.0 * f64::from(y)), (1.0, 1.0)))).collect();
        let lower = super::KnockoutBounds::new(grid.iter().copied().enumerate().collect());
        let sheet = super::PrintAreas::Clip(Rect::new(0.0, 0.0, 200.0, 200.0), None);
        let root = super::PrintAreas::Knockout(&lower, grid.len(), &sheet);
        let nested = super::PrintAreas::Knockout(&lower, grid.len(), &root);
        super::KNOCKOUT_INTERSECTIONS.set(0);
        for rect in grid.iter().step_by(100) {
            assert!(nested.meets(*rect));
            assert!(!nested.meets(*rect + craft_geom::Vec2::new(1.0, 0.0)));
        }
        assert!(super::KNOCKOUT_INTERSECTIONS.get() < grid.len());
    }

    #[test]
    fn nested_knockout_regions_keep_overlap_once_and_preserve_gaps() {
        let sheet = super::PrintAreas::Sheet(&[Rect::new(0.0, 0.0, 20.0, 20.0)]);
        let left = Rect::new(1.0, 1.0, 8.0, 8.0);
        let upper = Rect::new(3.0, 3.0, 10.0, 10.0);
        let right = Rect::new(12.0, 1.0, 18.0, 8.0);
        let lower = super::KnockoutBounds::new([left, upper, right].into_iter().enumerate().collect());
        let outer = super::PrintAreas::Knockout(&lower, 3, &sheet);
        let inner = super::PrintAreas::Knockout(&lower, 2, &outer);
        assert!(inner.meets(left.intersect(upper)));
        assert!(inner.meets(Rect::new(8.0, 3.0, 10.0, 4.0)));
        assert!(!inner.meets(Rect::new(10.0, 3.0, 12.0, 4.0)));
        assert!(!inner.meets(right), "a higher object cannot contribute lower paint");
        let only_right = super::PrintAreas::Clip(right, Some(&inner));
        assert!(!only_right.meets(left.union(right)), "the lower bounds and parent clips must meet in the same place");
    }

    #[test]
    fn nested_knockout_regions_bound_checks_in_an_outer_gap() {
        let bounds = Rect::new(0.0, 0.0, 20.0, 20.0);
        let sheet_rects = [bounds];
        let sheet = super::PrintAreas::Sheet(&sheet_rects);
        let outer_lower = super::KnockoutBounds::new([(0, Rect::new(0.0, 0.0, 8.0, 20.0)), (1, Rect::new(12.0, 0.0, 20.0, 20.0))].into());
        let inner_lower = super::KnockoutBounds::new((0..16).map(|order| (order, bounds)).collect());
        let outer = super::PrintAreas::Knockout(&outer_lower, 2, &sheet);
        let first = super::PrintAreas::Knockout(&inner_lower, 16, &outer);
        let second = super::PrintAreas::Knockout(&inner_lower, 16, &first);
        let third = super::PrintAreas::Knockout(&inner_lower, 16, &second);
        let deepest = super::PrintAreas::Knockout(&inner_lower, 16, &third);
        let gap = Rect::new(9.0, 2.0, 11.0, 4.0);
        super::KNOCKOUT_INTERSECTIONS.set(0);
        assert!(!deepest.meets(gap));
        let checks = super::KNOCKOUT_INTERSECTIONS.get();
        assert!(checks <= super::KNOCKOUT_INTERSECTION_LIMIT, "{checks} intersection checks");

        // An inconclusive query keeps the warning.
        let mut remaining = 1;
        super::KNOCKOUT_INTERSECTIONS.set(0);
        assert!(deepest.meets_with_budget(super::PrintQuery { bounds: gap, trace: None }, &mut remaining));
        assert_eq!(super::KNOCKOUT_INTERSECTIONS.get(), 1);
    }

    #[test]
    fn crossing_knockout_bounds_do_not_fragment_into_grid_cells() {
        let count = 128;
        let side = f64::from(count * 2);
        let sheet = super::PrintAreas::Clip(Rect::new(0.0, 0.0, side, side), None);
        let strips: Vec<_> = (0..count)
            .flat_map(|i| {
                let start = f64::from(i * 2);
                [Rect::new(start, 0.0, start + 1.0, side), Rect::new(0.0, start, side, start + 1.0)]
            })
            .collect();
        let lower = super::KnockoutBounds::new(strips.iter().copied().enumerate().collect());
        let region = super::PrintAreas::Knockout(&lower, strips.len(), &sheet);
        assert!(lower.rects.len() <= strips.len());
        super::KNOCKOUT_INTERSECTIONS.set(0);
        assert!(region.meets(Rect::new(0.0, 0.0, side, side)));
        assert!(region.meets(Rect::new(0.25, 1.25, 0.75, 1.75)));
        assert!(!region.meets(Rect::new(1.25, 1.25, 1.75, 1.75)));
        assert!(super::KNOCKOUT_INTERSECTIONS.get() <= 2 * strips.len());
    }

    #[test]
    fn nested_knockout_regions_stop_at_full_lower_coverage() {
        let sheet = Rect::new(0.0, 0.0, 512.0, 2.0);
        let clips: Vec<_> = (0..256).map(|i| Rect::from_origin_size((2.0 * f64::from(i), 0.0), (1.0, 1.0))).collect();
        let areas = super::PrintAreas::Sheet(&clips);
        let lower = super::KnockoutBounds::new((0..clips.len()).map(|i| (i, sheet)).collect());
        let nested = super::PrintAreas::Knockout(&lower, clips.len(), &areas);
        super::KNOCKOUT_INTERSECTIONS.set(0);
        assert!(nested.meets(sheet));
        assert!(super::KNOCKOUT_INTERSECTIONS.get() < clips.len());
    }
}
