//! Type › Retype (#4934), phase 1: outlined text whose glyph shapes are glyphs of a font the app
//! has becomes live point text again, in that font and size, at the same baseline.
//!
//! Behaviour follows the public description of Illustrator's Retype
//! (<https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html>,
//! <https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/apply-retype-suggested-fonts-to-live-text.html>):
//! select outlined text and Retype finds the fonts that match it, from the fonts on the device among
//! others, for use as live text. Illustrator ranks candidate fonts in a panel; this phase is local
//! and exact instead, and sets the text itself, as #4934 asks. Each selected glyph shape (a path or compound
//! path, inside groups too) is compared with the glyphs of the candidate fonts
//! ([`vectorcraft_text::retype`]), the same up to uniform scale, rotation and translation. Matched
//! glyphs map back to characters through the font's cmap and are rebuilt as point text, one object
//! per line of glyphs, with the first glyph's fill and stroke. A line whose glyphs are evenly spaced
//! apart takes that spacing as its tracking ([`Line::tracked`]), and lines stacked at one leading
//! and lined up at their starts, ends or centers become one area type object ([`blocks`]). Shapes
//! that match no font stay as they are and are reported.
//!
//! With a `tolerance`, a shape that matches no glyph exactly may still nearly match one: another
//! version of the font, or the outline simplified or built another way
//! ([`RetypeIndex::near_matches`]); each line reports how closely its glyphs fit. A compound path
//! holding several glyphs (a word outlined as one path) is split into its glyphs
//! ([`vectorcraft_text::retype::clusters`]), and becomes type only when every one of them does.
//! The tolerance, the score and the splitting rules are VectorCraft's own. Letters united into one
//! contour are cut apart and matched nearly ([`united`]).
//!
//! A selected placed image is traced in black and white, its ink parts grouped into letters, and
//! each letter matched as an outlined glyph is, with a tolerance ([`image`]). Letters that touch are
//! one part, which is read as letters when it is no glyph ([`touching`]). The identify-fonts
//! page has Retype find the fonts of text in a selected image; setting that text as new type above
//! the image, which stays, one point type object per matched run of a row, is VectorCraft's own.

use std::collections::BTreeSet;
use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use craft_geom::FillRule;
use kurbo::{Affine, BezPath, Point, Rect, Shape as _, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, CharStyle, Document, Node, NodeId, NodeKind, TextObject, TextRun};
use vectorcraft_text::retype::{GlyphMatch, MAX_NEAR_KEYS, NEAR_SHAPE_WORK, NearKey, RetypeIndex, Script, near_key};
use vectorcraft_text::{FontDb, TextLayout};

use super::compositefonts::hidden_family_text;
use super::edit::selected_roots;
use super::textwrap::MAX_WRAP_WORK;
use super::{CommandSpec, EngineError, Result, Session, bad, cmd, has_selected_path};

/// At most this many shapes are compared.
const MAX_PIECES: usize = 2048;
/// Groups deeper than this are not looked into.
const MAX_DEPTH: usize = 16;
/// Extra families named by `fonts`.
const MAX_FONT_PARAMS: usize = 32;

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "type.retype",
        "Retype",
        ["Type"],
        None,
        "{fonts?: [family…], tolerance?: 0..0.05 (default 0: exact matches only; 0.03 for the letters traced from an image, 0.02 for outlined letters united into one contour), threshold?: 0..255 (default 128), installed?: bool} turn the selected outlined text, and the text in selected placed images, back into live type: a selected image is traced in black and white (threshold is a whole number: pixels darker than it are ink, or the opaque pixels at least as light as it when most of the image, most of its border and nine tenths of the border's opaque pixels are darker, or when at least a tenth of it is transparent and no opaque pixel is darker, unless the image has darker pixels and that light ink is panels behind dark text (more than half of it in parts with three or more holes that are at least half inked, or all of it, specks of a hundredth of that part's pixels aside, within the box of one part with a hole that is at least three quarters inked) or the image is colorized and its white is clear on the canvas with Overprint Preview off), the letters in the opaque pixels left over are read too (those inside one ink part, or inside none and clear of the image's edge, together, when at least half of them match glyphs and one of those is a letter or a digit), its ink parts are grouped into letters (the dot of an i, an accent, the parts of a colon, a semicolon, an equals sign, a double quotation mark, an exclamation or a question mark), specks of ink far from any letter are dropped, and each letter is matched whole against the glyphs within the tolerance, in loaded fonts, document fonts and families named in fonts (loaded on demand); the letters none of those fonts match are then looked for in the installed fonts not loaded yet, unless installed is false, except the one letter left of an image that holds several: every file within the limits given below is read, each font is compared with up to 8 of those letters that are not plain shapes (8,000,000,000 outline point comparisons at most in all), and of the 32 fonts that match the most of them (at least two in one image, or the only letter of an image; their files hold 256 MiB at most), taken the best first, those with a qualifying hit that no earlier font covers are loaded; the image stays, and its matched letters become point text above it, one object per matched run of a row (an unmatched letter splits the row), filled with the mean color of its ink, with the image's opacity and blend mode, and the image leaves the selection; an image inside a selected group, an image that is not editable or is distorted, an image with its own opacity mask or effects, and an image in a clipped or masked group or layer or in a group or layer with effects are not read; letters that touch are one shape, which, when it is no glyph itself, is cut from top to bottom at the narrow places of its ink and read as letters when every piece is a glyph of one font within the tolerance, at one size, turn and baseline, those of the matched letters beside it in its row, and it does not read about as well with other cuts (at most 64 shapes and 2048 pieces per command, each shape cut at its 8 narrowest places); other shapes of several letters (letters that overlap deeply or lean over each other) stay in the image (VectorCraft's own rules); selected outlined text (glyph paths and compound paths, inside groups too) becomes live type: each shape is matched against the glyphs of the fonts the app has loaded, the document's fonts and the families in fonts, the same up to uniform scale, rotation and translation; with a tolerance above 0, a shape that is no glyph exactly may nearly be one (an outline simplified, a curve split in two, contours in another order, start or direction) when its leftover distance from the glyph, relative to the shape's outline spread (the root mean square distance of its sampled outline points from their center), is at most the tolerance (VectorCraft's own measure; shapes of at most 8 contours); a compound path holding several glyphs (a word outlined as one path, at most 256 contour groups, 512 contours and 65,536 path elements, and 16,384 contours per command) is split into them (a part matching exactly also with its contours the other way round, or with only some of them so, as an o's counter alone in an even-odd compound), and becomes type only when every one of them matches; a stroked shape that matches no glyph exactly is compared with the outside of each glyph of the loaded fonts whose contours overlap, which is what Create Outlines gives for stroked type (at most 131,072 glyphs drawn and 4,096 outsides compared); a shape that matches nothing, as a whole or split, is read as letters united into one contour unless tolerance is 0, level or else at the turn its straight edges share: each piece of its ink is a glyph (nearly, too) or is cut as the letters that touch in an image are, both within those limits, in the loaded fonts, and the shape becomes type only when every piece reads, all in one font, with a letter or digit that is more than a bar and not as one glyph repeated; a piece that a glyph fits whole, turned or within 0.03 too, is never cut, a united shape with a stroke stays an outline, and one with an opacity below 100%, a blend mode other than Normal or a gradient or pattern fill becomes type only as one line (VectorCraft's own rules); shapes none of those fonts match are then compared in the same way (the tolerance and the splitting included) with the installed fonts not loaded yet, unless installed is false (true, omitted or null: compared): their files are read smallest first, one at a time, until each such shape matches the fonts read, leaving out files over 256 MiB and the files and faces past 2 GiB read or 500,000 glyphs drawn in all, and a font whose glyphs match such a shape, or complete the glyphs of a split one with the fonts found before it, is loaded, unless its file now has another size or modification time than when it was read (then it is not found, and the next search reads the file as it is now); the fonts that complete a split one load together, and none of them loads when one of their files changed or another font of the family, style and version of one read before loaded after that read (a loaded font of the completing font's names is matched with the shape again in its place); a plain shape (one contour of up to four straight edges, such as a rectangle) starts no such reading and matches only a font the other shapes found; a cancel stops between files; matched glyphs become point text in that font and size at the same baseline, one object per line unless lines stack into one (below), with the first glyph's fill, stroke, opacity and blend mode, in one undo step; a line of three or more matched glyphs (one with a near match only when untracked type does not draw all of it) takes the spacing most of its gaps share as its tracking (pair kerning left out) when tracked type draws all of it in place, or more of it than untracked type (when untracked type also draws it, untracked type is kept if the tracking is under one unit or the tracked type would drop a gap one space wide (a b c keeps its spaces), and the tracked type otherwise), and negative tracking only when the line is opaque, Normal, with a solid fill or none and no stroke (its glyphs may overlap); lines that follow each other in paint order with the same group, paint, font, size, turn and tracking (an untracked line of one or two glyphs takes the others' tracking), each one the same leading (0.25 to 3 times the size) below the one before, and lined up at their starts, ends or centers become one area type object with that leading (Auto when Auto gives it) and left, right or center alignment, or one multi-line point type object when area type (after Text Wrap) would not draw the outlines' glyphs in their places or when checking the Text Wrap objects on the changed layers would copy more than 2,000,000 anchors, subpaths and shapes; where even that type would move a glyph, the lines before that glyph's line stay one object and the rest are joined again from that line; lines with an opacity below 100%, a blend mode other than Normal, a gradient or pattern fill or a stroke stay one object each; a line splits where its type would not draw the outlines' glyphs in their places (uneven spacing, manual kerning, font substitutions; with a tolerance, within it), and before a near-matched glyph the line's size and turn would draw further from its shape than the tolerance; a glyph must also paint the area the shape paints under its fill rule (a nonzero compound whose inner contour runs the same way as its outer one paints its center, so a ring glyph does not replace it; a counter narrower than three times the outline tolerance across in some direction, an outline too large to check, or parts of a split compound that overlap where its fill rule leaves the overlap unpainted, or that overlap at all when the compound has an opacity below 100%, a blend mode other than Normal, a gradient or pattern fill or a stroke, also keep the shape an outline); shapes that match no font, a combining mark that would start a line (a shape whose first 16 matched glyphs include another character's starts it as that character), glyphs type cannot draw as they are, and shapes with their own opacity mask stay as they are. Retype compares no shape with an installed font that a composite font of the document hides → {ids (the new type), texts (lines joined by \\n), fonts: [{family, style, size, tracking (1/1000 em), leading (pt, null for Auto or one line), area (bool), score (how closely the line's least close glyph fits, 1 for exact, 0 at a leftover distance of 0.05)}], unmatched: [id…] (shapes that stayed as they are when another shape became type), imageLettersUnmatched (letters that entered matching and did not become type, excluding letters omitted by either processing limit), imagesNotRead: [id…] (selected images that were not read), truncated (outlines and image letters share a 2048-piece limit, which can stop within an image row; shapes past that or 16 nested groups, or whole rows of an image past 4,096 ink parts, were left out, a limit left letters that touch or are united unread, or near matching ran out of comparisons with a shape unmatched or while a shape was looked up in the font of the line before it), installed: {read (installed faces compared), skipped (installed faces those limits left out or left partly compared)}, warning?: text (names the hidden font families when shapes or image letters stay as they are. With installed false, it names only loaded families), warningDetails?: [text…] (one warning per hidden family)}; an error, with no unmatched list, when no shape becomes type (it gives the count checked, what the limits left out and the hidden font families), when the only selected images are not read, when tolerance is not a number from 0 to 0.05, when threshold is not a whole number from 0 to 255, or when installed is not true, false or null",
        has_retypable,
        retype
    )]
}

/// A path or a placed image is selected.
fn has_retypable(s: &Session) -> std::result::Result<(), String> {
    has_selected_path(s).or_else(|e| super::menucmds::has_image(s).map_err(|_| e))
}

#[path = "retype_fonts.rs"]
pub(super) mod fonts;
#[path = "retype_image.rs"]
mod image;
#[path = "retype_inks.rs"]
mod inks;
#[path = "retype_installed.rs"]
mod installed;
#[path = "retype_outside.rs"]
mod outside;
#[path = "retype_scan.rs"]
pub(super) mod scan;
#[path = "retype_similar.rs"]
pub(super) mod similar;
#[path = "retype_touching.rs"]
mod touching;
#[path = "retype_united.rs"]
mod united;

pub use installed::{RetypeFound, RetypeRun, RetypeSearch};
pub use similar::{SimilarFont, SimilarResult, SimilarSearch};

/// A shape to match: a path or compound path, in document space.
#[derive(Clone)]
struct Piece {
    id: NodeId,
    /// The group or layer holding it: glyphs of different groups, which may composite
    /// differently, never share a line.
    parent: Option<NodeId>,
    /// Other art (not retyped) lies between it and the shape before it, so the type after that
    /// art must stay painted after it: the line ends here.
    after_barrier: bool,
    path: BezPath,
    /// The shape is filled by the nonzero rule, not the even-odd rule.
    nonzero: bool,
    /// The shape has a visible fill: a shape that only has a stroke paints no area to compare.
    filled: bool,
    appearance: Appearance,
    /// The shape's own transparency, which the new type takes.
    opacity: f32,
    blend: vectorcraft_color::BlendMode,
    /// The shape has what type cannot take (its own opacity mask, more than one fill or stroke,
    /// effects, a brush, width profile or arrowheads): it stays an outline.
    keeps_outline: bool,
    /// The placed image the shape is a letter of ([`image::letters`]), which stays: `id` is then
    /// no object's (ids from the document's next free id on).
    image: Option<NodeId>,
    /// For a letter in the other ink of its image ([`inks`]): the number of the group it is in, among
    /// that image's groups.
    other: Option<usize>,
    /// For such a letter: what it adds to the color of its group, which only the letters that the limits
    /// keep have a part in ([`inks::first_of`]).
    sampled: Option<image::Sampled>,
}

impl Piece {
    /// Whether it is a letter traced in the ink its image is read in first: the installed fonts are
    /// searched for those alone.
    fn in_first_ink(&self) -> bool {
        self.image.is_some() && self.other.is_none()
    }
}

/// Whether a shape with the box `bounds` reaches into `area` while its middle lies outside it. Of letters
/// that touch or are united, the shape they make can lie so when one of them is centered in the area.
fn lies_across(bounds: Rect, area: Rect) -> bool {
    !area.contains(bounds.center()) && bounds.overlaps(area)
}

/// The shapes [`collect_in`] keeps.
#[derive(Clone, Copy)]
enum Keep {
    All,
    /// Those whose middle lies in the area.
    In(Rect),
    /// Those that lie across the edge of the area ([`lies_across`]). A plain shape is no letters.
    Across(Rect),
}

impl Keep {
    fn takes(self, path: &BezPath) -> bool {
        match self {
            Keep::All => true,
            Keep::In(area) => area.contains(path.bounding_box().center()),
            Keep::Across(area) => lies_across(path.bounding_box(), area) && !vectorcraft_text::retype::is_plain(path),
        }
    }
}

/// The shapes in `n` (held by `parent`), in paint order. `barrier` is set when art that is not a
/// shape lies before the next one; it starts set for a root that does not follow the last root.
/// `truncated` is set when shapes past [`MAX_PIECES`] or [`MAX_DEPTH`] were left out.
fn collect(n: &Node, parent: Option<NodeId>, depth: usize, barrier: &mut bool, truncated: &mut bool, out: &mut Vec<Piece>) {
    collect_in(n, parent, depth, Keep::All, barrier, truncated, out);
}

/// [`collect`], with only the shapes that `keep` takes: the others take no place of [`MAX_PIECES`].
fn collect_in(n: &Node, parent: Option<NodeId>, depth: usize, keep: Keep, barrier: &mut bool, truncated: &mut bool, out: &mut Vec<Piece>) {
    if depth > MAX_DEPTH {
        *barrier = true;
        *truncated = true;
        return;
    }
    // Nothing more is taken, and that is known.
    if *truncated && out.len() >= MAX_PIECES {
        *barrier = true;
        return;
    }
    // Hidden and locked art is left as it is: a hidden glyph must not come back as visible type.
    if !n.visible || n.locked {
        *barrier = true;
        return;
    }
    let piece = |path: BezPath, after_barrier: bool, rule: FillRule| Piece {
        id: n.id,
        parent,
        after_barrier,
        path,
        nonzero: rule == FillRule::NonZero,
        filled: n.appearance.fill().is_some_and(|f| f.visible && !f.paint.is_none()),
        appearance: (*n.appearance).clone(),
        opacity: n.opacity,
        blend: n.blend,
        keeps_outline: n.extras().mask.is_some() || !type_can_paint(&n.appearance),
        image: None,
        other: None,
        sampled: None,
    };
    match &n.kind {
        NodeKind::Group { children, clip: false } => {
            for c in children {
                collect_in(c, Some(n.id), depth + 1, keep, barrier, truncated, out);
            }
        }
        // Only closed shapes can be glyphs: an open path stroked along a glyph's outline is not one.
        NodeKind::Path { path, rule, clipping: false, guide: false, .. } if path.is_closed() => {
            let path = path.to_bezpath();
            if !keep.takes(&path) {
                *barrier = true;
                return;
            }
            if out.len() >= MAX_PIECES {
                (*barrier, *truncated) = (true, true);
                return;
            }
            out.push(piece(path, std::mem::take(barrier), *rule))
        }
        NodeKind::Compound { children, rule } => {
            let mut path = BezPath::new();
            for c in children {
                match &c.kind {
                    // A hidden or locked path keeps its whole compound as it is.
                    NodeKind::Path { path: p, .. } if p.is_closed() && c.visible && !c.locked => path.extend(p.to_bezpath()),
                    _ => {
                        *barrier = true;
                        return;
                    }
                }
            }
            if !keep.takes(&path) {
                *barrier = true;
                return;
            }
            if out.len() >= MAX_PIECES {
                (*barrier, *truncated) = (true, true);
                return;
            }
            out.push(piece(path, std::mem::take(barrier), *rule));
        }
        // Live type, images, clip groups and the rest stay, and the type after them stays after them.
        _ => *barrier = true,
    }
}

/// Can type's character style paint `ap` as it is: a basic appearance (at most one fill and one
/// stroke, no effects, no item opacity or blend), with a plain stroke?
fn type_can_paint(ap: &Appearance) -> bool {
    ap.is_basic() && ap.stroke().is_none_or(|s| s.start_arrow.is_none() && s.end_arrow.is_none() && s.profile.is_none() && s.brush.is_none())
}

/// The faces to match against: the families in `fonts`, the document's fonts, the faces earlier
/// searches of the installed fonts loaded ([`installed::found`]), then every other loaded face, of all of
/// them those that type can be set in ([`installed::is_usable`]). With `script`, those a search limited to it
/// compares alone, and no family it does not read is loaded.
fn candidate_faces(
    db: &FontDb,
    d: &Document,
    fonts: &[String],
    script: Option<vectorcraft_text::retype::Script>,
) -> Vec<Arc<vectorcraft_text::FontFace>> {
    let compared = |f: &vectorcraft_text::FontFace| installed::is_usable(db, f) && script.is_none_or(|s| s.compares(f));
    let mut families: Vec<String> = fonts.iter().take(MAX_FONT_PARAMS).cloned().collect();
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            for r in &t.runs {
                if !families.contains(&r.style.font_family) && families.len() < vectorcraft_text::retype::MAX_FACES {
                    families.push(r.style.font_family.clone());
                }
            }
        }
    });
    let cap = vectorcraft_text::retype::MAX_FACES;
    let mut faces = vec![];
    'families: for f in &families {
        if script.is_some_and(|s| !s.reads(db, f)) {
            continue;
        }
        for style in db.styles(f) {
            // No more faces are loaded than the index takes.
            if faces.len() >= cap {
                break 'families;
            }
            if let Some(face) = db.face(f, &style)
                && compared(&face)
                && !faces.iter().any(|k: &Arc<vectorcraft_text::FontFace>| k.id() == face.id())
            {
                faces.push(face);
            }
        }
    }
    // The faces earlier searches of the installed fonts found, then the other loaded faces.
    for face in installed::found(db).into_iter().chain(db.loaded_faces()) {
        if faces.len() >= cap {
            break;
        }
        if compared(&face) && !faces.iter().any(|k| k.id() == face.id()) {
            faces.push(face);
        }
    }
    faces
}

/// `faces`, then the loaded faces that type can be set in and that are not among them.
fn with_other_loaded(db: &FontDb, mut faces: Vec<Arc<vectorcraft_text::FontFace>>) -> Vec<Arc<vectorcraft_text::FontFace>> {
    let listed: std::collections::HashSet<u32> = faces.iter().map(|f| f.id()).collect();
    faces.extend(installed::usable_faces(db).into_iter().filter(|f| !listed.contains(&f.id())));
    faces
}

/// One line of retyped glyphs.
#[derive(Clone)]
struct Line {
    pieces: Vec<NodeId>,
    /// Tracking in 1/1000 em, added after each character, spaces included.
    tracking: f64,
    /// What each piece matched, as `pieces`.
    matches: Vec<GlyphMatch>,
    /// Every glyph the first piece fits, while the line holds only it: the next glyph may tell
    /// which one it is (see [`join`]).
    first_cands: Vec<GlyphMatch>,
    text: String,
    face: Arc<vectorcraft_text::FontFace>,
    scale: f64,
    angle: f64,
    origin: Point,
    end: Point,
    appearance: Appearance,
    parent: Option<NodeId>,
    opacity: f32,
    blend: vectorcraft_color::BlendMode,
    /// The tolerance near matches were taken with (0: exact only): a near-matched glyph may differ
    /// that much in size, turn and place from the rest of its line ([`Self::slack_for`]).
    slack: f64,
    /// The placed image the line's letters are in: its type goes above the image, which stays.
    image: Option<NodeId>,
}

impl Line {
    fn dir(&self) -> Vec2 {
        Vec2::new(self.angle.cos(), self.angle.sin())
    }

    /// The slack glyph `m` of this line is allowed: [`Self::slack`] when `m` or the line's first
    /// glyph, whose size and turn the line takes, is a near match, else 0.
    fn slack_for(&self, m: &GlyphMatch) -> f64 {
        if m.exact && self.matches.first().is_none_or(|f| f.exact) { 0.0 } else { self.slack }
    }

    /// How much better, in points, spaces must fit the gap between glyphs `a` and `b` of this line than the
    /// joined pair does to be read there: more than rounding, and for a near match more than the tolerance it
    /// may lie from its place by, since in tight tracking spaces with hardly any advance fit any gap.
    fn space_margin(&self, a: &GlyphMatch, b: &GlyphMatch) -> f64 {
        self.size() * self.slack_for(a).max(self.slack_for(b)).max(1e-5)
    }

    /// Is shape `pc` in this line's group and image, with its paint and transparency?
    fn paints_like(&self, pc: &Piece) -> bool {
        pc.parent == self.parent && pc.image == self.image && pc.appearance == self.appearance && pc.opacity == self.opacity && pc.blend == self.blend
    }

    /// May shape `pc` be a glyph after the last one of this line, by its place alone: is it at most
    /// one and a half times the size above the baseline and one below, and not all before that glyph?
    fn may_reach(&self, pc: &Piece) -> bool {
        let size = self.size();
        let b = (Affine::rotate(-self.angle) * Affine::translate(-self.origin.to_vec2()) * pc.path.clone()).bounding_box();
        let along = |p: Point| (p - self.origin).dot(self.dir());
        let last = self.matches.last().map_or(0.0, |m| along(m.origin));
        b.y0 > -1.5 * size && b.y1 < size && b.x1 > last.min(along(self.end) - size * 0.25)
    }

    /// Does glyph `m` of shape `pc` continue this line ([`Self::paints_like`], with the same
    /// font, size and turn, on its baseline, after its end)?
    fn continues(&self, pc: &Piece, m: &GlyphMatch) -> bool {
        let size = self.scale * self.face.units_per_em();
        let d = m.origin - self.origin;
        let dir = self.dir();
        let across = d.cross(dir).abs();
        let slack = self.slack_for(m);
        self.paints_like(pc)
            && m.face.id() == self.face.id()
            // One size and turn for the whole line: the type sets every glyph at the first one's.
            && (m.scale - self.scale).abs() <= self.scale * slack.max(1e-4)
            // Wrapped: type turned 180° has angles near +π and −π.
            && ((m.angle - self.angle + PI).rem_euclid(TAU) - PI).abs() < slack.max(1e-5)
            && across < size * 0.05
            // After the line's end, or, for type tracked tighter than that, still ahead of the
            // last glyph's start (by more than rounding); the layout check decides whether it fits.
            && ((m.origin - self.end).dot(dir) > -size * 0.25
                || self.matches.last().is_some_and(|last| (m.origin - last.origin).dot(dir) > size * 1e-3))
    }

    fn size(&self) -> f64 {
        self.scale * self.face.units_per_em()
    }

    /// The shapes of the one-contour glyphs that stand alone on this line: neither the glyph before
    /// nor the one after continues it by starting after the end of the glyph before it. A glyph
    /// that joined the line only through the tight-tracking test counts as alone. A line of three
    /// glyphs or more is type (its tracking can be read), so none of its glyphs is alone.
    fn lone_one_contour(&self) -> Vec<NodeId> {
        if self.matches.len() >= 3 {
            return vec![];
        }
        let dir = self.dir();
        let size = self.size();
        // Does glyph `k` start after the end of the glyph before it, less a quarter em?
        let after_previous = |k: usize| match (k.checked_sub(1).and_then(|j| self.matches.get(j)), self.matches.get(k)) {
            (Some(a), Some(b)) => (b.origin - (a.origin + dir * (a.face.advance(a.gid) * a.scale))).dot(dir) > -size * 0.25,
            _ => false,
        };
        let n = self.matches.len();
        (0..n)
            .filter(|&k| !after_previous(k) && !after_previous(k + 1))
            .filter_map(|k| self.matches.get(k).filter(|m| m.contours == 1).and_then(|_| self.pieces.get(k).copied()))
            .collect()
    }

    /// Does line `other` run on from this one, or into it, as the letters of one word do: the same
    /// group and paint, the same font, size, turn and baseline within `slack`, and at most half an em apart?
    fn beside(&self, other: &Line, slack: f64) -> bool {
        let dir = self.dir();
        let size = self.size();
        let near = |gap: Vec2| (-0.25..=0.5).contains(&(gap.dot(dir) / size));
        let one_line = self.matches.first().zip(other.matches.first()).is_some_and(|(a, m)| touching::on_one_line(a, m, slack));
        self.parent == other.parent
            && self.appearance == other.appearance
            && self.opacity == other.opacity
            && self.blend == other.blend
            && one_line
            && (near(other.origin - self.end) || near(self.origin - other.end))
    }

    /// The line's tracking in points.
    fn tracking_pt(&self) -> f64 {
        self.tracking * self.size() / 1000.0
    }

    fn push(&mut self, id: NodeId, m: &GlyphMatch) {
        self.push_joined(id, m, None);
    }

    /// For each of `ms`'s glyphs, the distance along the line to the next when untracked type sets
    /// them with no spaces (their advances and pair kerning), and when it sets one space between
    /// them (the glyph's own advance plus a space where type draws no such layout), taking the
    /// characters laid out from `budget`; `None` when the budget is short or type does not draw
    /// every glyph without spaces.
    fn pair_steps(&self, ms: &[GlyphMatch], system_layout: bool, budget: &mut usize) -> Option<Vec<(f64, f64)>> {
        *budget = budget.checked_sub(ms.len().saturating_mul(3))?;
        let dir = self.dir();
        let mut bare = self.clone();
        bare.tracking = 0.0;
        let mut origins = |text: String| -> Vec<Point> {
            bare.text = text;
            let t = bare.probe(system_layout);
            let lay = lay_out(&t);
            lay.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| t.xf * (g.xf * Point::ORIGIN)).collect()
        };
        let joined = origins(ms.iter().map(|m| m.ch).collect());
        if joined.len() != ms.len() {
            return None;
        }
        let spaced = origins(ms.iter().map(|m| m.ch.to_string()).collect::<Vec<_>>().join(" "));
        let space = space_advance(&self.face) * self.scale;
        let spaced_ok = spaced.len() == ms.len();
        Some(
            ms.iter()
                .enumerate()
                .zip(joined.windows(2))
                .map(|((i, m), p)| {
                    let own = m.face.advance(m.gid) * m.scale + space;
                    let apart = match (spaced_ok, spaced.get(i), spaced.get(i + 1)) {
                        (true, Some(a), Some(b)) => (*b - *a).dot(dir),
                        _ => own,
                    };
                    ((p[1] - p[0]).dot(dir), apart)
                })
                .collect(),
        )
    }

    /// [`Line::push`], with `steps` the distances [`Line::pair_steps`] gives for the pair of the
    /// line's last glyph and `m`. With `steps`, a gap reads as spaces only when they fit it better
    /// than the joined pair does, as when the tracking is measured, however narrow the gap is.
    fn push_joined(&mut self, id: NodeId, m: &GlyphMatch, steps: Option<(f64, f64)>) {
        // Without `steps`, a gap, past the tracking, wider than half a space before the glyph is
        // spaces the outlines left no shape for. Each space takes the tracking too.
        let dir = self.dir();
        let tr = self.tracking_pt();
        let gap = (m.origin - self.end).dot(dir) - tr;
        // Tracking tighter than a space's width gives each space a negative advance.
        let face_space = space_advance(&self.face) * self.scale;
        let space = face_space + tr;
        let spaces = if space.abs() > 1e-9 { gap / space } else { 0.0 };
        let n = match steps {
            Some((joined, apart)) => {
                let d = (m.origin - self.matches.last().map_or(self.origin, |p| p.origin)).dot(dir);
                // How far `n` spaces set the glyph from where the outlines put it: the pair with one
                // space between them is `apart`, and each further space adds a space and the tracking.
                let spaced_err = |n: usize| (d - apart + face_space - tr - n as f64 * space).abs();
                // Kerning against a space widens or narrows the gap, so the count the gap gives, the
                // counts next to it and the count the measured distance gives are compared; the
                // rounded count wins a tie.
                let measured = (d - apart + face_space - tr) / space;
                let best = [spaces.round(), spaces.floor(), spaces.ceil(), measured.round()]
                    .into_iter()
                    .filter(|c| c.is_finite())
                    .map(|c| (c.max(1.0) as usize).min(64))
                    .min_by(|a, b| spaced_err(*a).total_cmp(&spaced_err(*b)))
                    .unwrap_or(1);
                // The joined pair wins a tie.
                let margin = self.matches.last().map_or(0.0, |p| self.space_margin(p, m));
                if (d - joined - tr).abs() <= spaced_err(best) + margin { 0 } else { best }
            }
            None if spaces.is_finite() && spaces > 0.5 => (spaces.round() as usize).clamp(1, 64),
            None => 0,
        };
        self.text.extend(std::iter::repeat_n(' ', n));
        self.text.push(m.ch);
        self.pieces.push(id);
        self.matches.push(m.clone());
        self.end = m.origin + dir * (m.face.advance(m.gid) * m.scale);
    }

    /// The line of this one's glyphs `from..to`, with its group, paint, transparency, tracking and
    /// the spaces between those glyphs.
    fn part(&self, from: usize, to: usize) -> Option<Line> {
        let mut text = String::new();
        let mut glyph = 0usize;
        for c in self.text.chars() {
            // The text after glyph `to - 1` is not read.
            if glyph >= to {
                break;
            }
            if c == ' ' {
                // Spaces before glyph `glyph`, after glyph `glyph - 1`.
                if glyph > from {
                    text.push(c);
                }
                continue;
            }
            if glyph >= from {
                text.push(c);
            }
            glyph += 1;
        }
        if glyph != to || to > self.matches.len() {
            return self.respaced(from, to, self.tracking);
        }
        let mut l = self.respaced(from, to.min(from.saturating_add(1)), self.tracking)?;
        l.pieces = self.pieces.get(from..to)?.to_vec();
        l.matches = self.matches.get(from..to)?.to_vec();
        let last = l.matches.last()?;
        l.end = last.origin + l.dir() * (last.face.advance(last.gid) * last.scale);
        l.text = text;
        Some(l)
    }

    /// The line of this one's glyphs `from..to` at `tracking`, with its group, paint and
    /// transparency, its spaces read again from the gaps at that tracking.
    fn respaced(&self, from: usize, to: usize, tracking: f64) -> Option<Line> {
        let (ids, ms) = (self.pieces.get(from..to)?, self.matches.get(from..to)?);
        let (first, m) = (ids.first()?, ms.first()?);
        let dir = Vec2::new(m.angle.cos(), m.angle.sin());
        let mut l = Line {
            pieces: vec![*first],
            tracking,
            matches: vec![m.clone()],
            first_cands: vec![],
            text: m.ch.to_string(),
            face: m.face.clone(),
            scale: m.scale,
            angle: m.angle,
            origin: m.origin,
            end: m.origin + dir * (m.face.advance(m.gid) * m.scale),
            appearance: self.appearance.clone(),
            parent: self.parent,
            opacity: self.opacity,
            blend: self.blend,
            slack: self.slack,
            image: self.image,
        };
        for (id, m) in ids.iter().zip(ms).skip(1) {
            l.push(*id, m);
        }
        Some(l)
    }

    /// The point type that sets this line, not yet laid out (for a layout check).
    fn probe(&self, system_layout: bool) -> TextObject {
        let style = CharStyle {
            font_family: self.face.family.clone(),
            font_style: self.face.style.clone(),
            // The version that matched, when two of the family and style are loaded.
            font_version: (!self.face.version.is_empty()).then(|| self.face.version.clone()),
            // Each outlined glyph was drawn on its own; a ligature would draw another shape.
            features: vec!["-liga".into()],
            size: self.scale * self.face.units_per_em(),
            tracking: self.tracking,
            fill: self.appearance.fill_paint(),
            stroke: self.appearance.stroke_paint(),
            stroke_width: self.appearance.stroke_width(),
            ..Default::default()
        };
        let mut style = style;
        if let Some(st) = self.appearance.stroke() {
            style.stroke_cap = st.cap;
            style.stroke_join = st.join;
            style.stroke_miter_limit = st.miter_limit;
            style.stroke_dash = st.dash.clone();
            style.stroke_align = st.align;
        }
        let mut t = TextObject::point(self.origin, &self.text, style);
        if self.angle != 0.0 {
            t.xf *= kurbo::Affine::rotate(self.angle);
        }
        t.para = super::create::new_type_para();
        t.system_layout = system_layout;
        t
    }

    /// The point type that sets this line, laid out and measured.
    fn text_object(&self, system_layout: bool) -> TextObject {
        let mut t = self.probe(system_layout);
        let layout = super::typecmd::refresh_bounds_with_layout(&mut t);
        // The cached layout geometry is in text space. Only the object's placement changes.
        t.xf = align_rtl_point(t.xf, &layout, &self.matches);
        t
    }

    /// The first of this line's glyphs its type does not draw as the outlines did: another glyph
    /// (a substitution the font makes) or the same glyph elsewhere (tracking, manual spacing,
    /// more space than whole spaces make); `None` when the type draws every glyph in its place.
    fn first_mismatch(&self, t: &TextObject) -> Option<usize> {
        let layout = lay_out(t);
        let xf = align_rtl_point(t.xf, &layout, &self.matches);
        first_mismatch_in(xf, &layout, &self.matches, self.size(), self.slack)
    }

    /// Along the line, where its first glyph starts and its last glyph's advance ends, from
    /// `from` (the tracking after the last glyph left out).
    fn span_from(&self, from: Point) -> (f64, f64) {
        let dir = self.dir();
        let last = self.matches.last().map_or(self.end, |m| m.origin + dir * (m.face.advance(m.gid) * m.scale));
        ((self.origin - from).dot(dir), (last - from).dot(dir))
    }

    /// This line with the tracking its glyphs are spaced by, when it has at least three glyphs.
    /// The glyphs are laid out untracked and without spaces, so each gap's extra is how much
    /// further apart the outlines are than the font's advances and pair kerning set them; a gap
    /// read as word spaces is measured from the glyph's own advance instead, as no pair kerning
    /// crosses a space. The extra most gaps share (the lower median, so that the word spaces of a
    /// few gaps do not count) places the word spaces; the tracking is then the lower median, over
    /// the gaps, of each gap's extra less its spaces, per character. The upper median of the
    /// extras is tried next, for a line whose word spaces are its tighter gaps, and last the lower
    /// median less one space, halved, for a line most of whose gaps hold a word space. A tracking within
    /// 0.05 of a whole number is tried rounded to it first, then as measured. A tracked line is
    /// kept when its type draws the whole line in place, or more of it from its start than
    /// untracked type does. When untracked type with the spaces also draws the whole line, the line stays
    /// untracked if the tracking is under one unit or the tracked reading drops a gap untracked
    /// type reads as one space. The line also stays as it is when its tracking is 0 or outside
    /// -1000..10000, and when its tracking is negative and the line does not paint the same as one
    /// object ([`paints_as_one`]: its glyphs may overlap). A near-matched glyph lies within the tolerance of
    /// where the font draws it, so a line with one stays untracked whenever untracked type draws all of it, and
    /// a gap in it is read as spaces only by [`Line::space_margin`]. A tracked reading of such a line that puts
    /// spaces where the line has none is kept only when more than half of its gaps hold no space
    /// ([`adds_spaces_widely`]). Each of the nine layouts at most takes
    /// its characters, spaces included, from `budget` before it runs; without enough left, the
    /// line stays as it is, or becomes the best tracked reading laid out before the budget ran out.
    fn tracked(self, system_layout: bool, budget: &mut usize) -> Line {
        let reach = self.text.chars().count();
        self.tracked_reaching(system_layout, budget, reach)
    }

    /// [`Line::tracked`] for a line whose tracking is applied to `reach` characters, its glyphs and
    /// the spaces between them: a measured tracking within 0.05 of a whole number is read as that
    /// number only when the difference moves the character `reach` places on by no more than the
    /// tolerance [`first_mismatch`] allows.
    fn tracked_reaching(self, system_layout: bool, budget: &mut usize, reach: usize) -> Line {
        let size = self.size();
        let n = self.pieces.len();
        if n < 3 || size <= 0.0 {
            return self;
        }
        // Each layout takes its characters, spaces included, from `budget` before it runs.
        let mut take = |text: &str| match budget.checked_sub(text.chars().count()) {
            Some(left) => {
                *budget = left;
                true
            }
            None => false,
        };
        if !take(&self.text) {
            return self;
        }
        let plain_miss = self.first_mismatch(&self.probe(system_layout));
        let dir = self.dir();
        // Where untracked type draws the glyphs of `text` (each layout dropped once read).
        let mut bare = self.clone();
        bare.tracking = 0.0;
        let mut origins = |text: String| -> Vec<Point> {
            bare.text = text;
            let t = bare.probe(system_layout);
            let lay = lay_out(&t);
            lay.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| t.xf * (g.xf * Point::ORIGIN)).collect()
        };
        // With no spaces. A line with a near match that untracked type draws needs no measure.
        let near = self.matches.iter().any(|m| !m.exact);
        let joined: String = self.matches.iter().map(|m| m.ch).collect();
        if (near && plain_miss.is_none()) || !take(&joined) {
            return self;
        }
        let drawn = origins(joined);
        if drawn.len() != n {
            return self;
        }
        // And with one space between each two glyphs (kerning against the space included).
        let spaced = self.matches.iter().map(|m| m.ch.to_string()).collect::<Vec<_>>().join(" ");
        if !take(&spaced) {
            return self;
        }
        let drawn_spaced = origins(spaced);
        // A font whose space has ink draws more glyphs: then the glyph's own advance stands in.
        let spaced_ok = drawn_spaced.len() == n;
        let space = space_advance(&self.face) * self.scale;
        // Each gap's extra over the joined pair, and over the pair with one space between them
        // plus a space (so the extra counts the spaces as the joined pair's extra counts none).
        let gaps: Vec<(f64, f64)> = self
            .matches
            .windows(2)
            .enumerate()
            .zip(drawn.windows(2))
            .filter_map(|((i, m), p)| match (m, p) {
                ([a, b], [pa, pb]) => {
                    let d = (b.origin - a.origin).dot(dir);
                    let apart = match (spaced_ok, drawn_spaced.get(i), drawn_spaced.get(i + 1)) {
                        (true, Some(qa), Some(qb)) => d - (*qb - *qa).dot(dir) + space,
                        _ => d - a.face.advance(a.gid) * a.scale,
                    };
                    Some((d - (*pb - *pa).dot(dir), apart))
                }
                _ => None,
            })
            .collect();
        let extra: Vec<f64> = gaps.iter().map(|g| g.0).collect();
        let margins: Vec<f64> = self.matches.iter().zip(self.matches.iter().skip(1)).map(|(a, b)| self.space_margin(a, b)).collect();
        // The spaces in each gap at a tracking of `tr` points: each space takes the tracking too,
        // and tracking tighter than a space's width gives it a negative advance. A gap reads as
        // spaces when they fit it better than the joined pair does.
        let spaces = |tr: f64| -> Vec<usize> {
            gaps.iter()
                .zip(&margins)
                .map(|((joined, apart), margin)| {
                    let step = space + tr;
                    // Spaces with no advance: one space, which still breaks the pair's kerning.
                    let s = if step.abs() > 1e-9 { (apart - tr) / step } else { 1.0 };
                    if !s.is_finite() {
                        return 0;
                    }
                    // At least one space: the space's own kerning can make it fit a narrower gap.
                    let k = (s.round().max(1.0) as usize).clamp(1, 64);
                    // Spaces only where they fit better by more than the margin.
                    if (apart - tr - k as f64 * step).abs() + margin < (joined - tr).abs() { k } else { 0 }
                })
                .collect()
        };
        // The tracking the gaps give when the word spaces are placed by `seed`.
        let measure = |seed: f64| -> Option<f64> {
            let per: Vec<f64> = gaps
                .iter()
                .zip(spaces(seed))
                .map(|((joined, apart), s)| if s == 0 { *joined } else { (apart - s as f64 * space) / (s + 1) as f64 })
                .collect();
            median(per, false).map(|g| g / size * 1000.0)
        };
        // The lower median of the extras places the word spaces first; the upper one second, for a
        // line whose word spaces are its tighter gaps (tracking tighter than a space).
        let lower = median(extra.clone(), false);
        // A line whose word gaps are most of its gaps has a space and two trackings in each extra
        // (tracking is added after the glyph and after the space): the seed then places the spaces
        // from the extra less one space, shared by the two. It goes last, so a reading that fits
        // without it is kept (an untracked "a b c" has no such tracking).
        // Where untracked type already draws the whole line, a space and a tracking of half its
        // advance less draw it too: that reading is not tried.
        let spaced_seed = lower.filter(|_| plain_miss.is_some()).map(|e| (e - space) / 2.0);
        let mut tries = vec![];
        for seed in [lower, median(extra, true), spaced_seed].into_iter().flatten() {
            let Some(measured) = measure(seed) else { continue };
            let rounded = round_tracking(measured);
            let drift = (rounded - measured).abs() / 1000.0 * size * reach.saturating_sub(1) as f64;
            for t in [rounded, measured] {
                if t != measured && drift > (size * 0.01).max(0.01) {
                    continue;
                }
                if !tries.contains(&t) {
                    tries.push(t);
                }
            }
        }
        // The spaces in each gap of the line as it is (the reading `plain_miss` checked).
        let mut plain_gaps = vec![];
        let mut run = 0usize;
        for (i, c) in self.text.chars().enumerate() {
            if c == ' ' {
                run += 1;
            } else {
                if i > 0 {
                    plain_gaps.push(run);
                }
                run = 0;
            }
        }
        let mut best: Option<(usize, Line)> = None;
        for t in tries {
            if t == 0.0 || !TRACKING.contains(&t) {
                continue;
            }
            if t < 0.0 && !paints_as_one(&self) {
                continue;
            }
            let mut tracked = self.clone();
            tracked.tracking = t;
            tracked.text = String::new();
            let gaps = spaces(t * size / 1000.0);
            for (k, (m, s)) in self.matches.iter().zip(std::iter::once(0).chain(gaps.iter().copied())).enumerate() {
                if k > 0 {
                    tracked.text.extend(std::iter::repeat_n(' ', s));
                }
                tracked.text.push(m.ch);
            }
            // A near-matched glyph out of its place is not explained by spaces in most of the gaps.
            // A reading the budget cannot lay out is skipped; the next may be shorter.
            if (near && adds_spaces_widely(&plain_gaps, &gaps)) || !take(&tracked.text) {
                continue;
            }
            // When both draw the whole line (gaps as wide as whole spaces), the tracked reading is
            // kept unless it drops a gap that untracked type reads as one space: such a gap is a
            // word space ("a b c"), and the line keeps its spaces.
            let drops_a_word_space = plain_gaps.iter().zip(&gaps).any(|(plain, tracked)| *plain == 1 && *tracked == 0);
            match (tracked.first_mismatch(&tracked.probe(system_layout)), plain_miss) {
                // Under a unit of tracking, or a word space the tracked reading drops, where
                // untracked type draws the line: no tracking.
                (None, None)
                    if (t.abs() < 1.0 && t.abs() / 1000.0 * size * reach.saturating_sub(1) as f64 <= (size * 0.01).max(0.01))
                        || drops_a_word_space =>
                {
                    return self;
                }
                (None, _) => return tracked,
                (Some(k), Some(p)) if k > p && best.as_ref().is_none_or(|(b, _)| k > *b) => best = Some((k, tracked)),
                _ => {}
            }
        }
        best.map_or(self, |(_, l)| l)
    }
}

/// Does line `l` paint the same as one object as glyph by glyph where its glyphs overlap: opaque,
/// Normal blend, a solid fill or none, and no stroke? One object composites its transparency and
/// blend once, spans a gradient over all of it, and strokes after filling every glyph.
fn paints_as_one(l: &Line) -> bool {
    paints_once(l.opacity, l.blend, &l.appearance)
}

/// Does art with `opacity`, `blend` and `appearance` paint its overlaps the same as one object
/// and as several ([`paints_as_one`])?
fn paints_once(opacity: f32, blend: vectorcraft_color::BlendMode, appearance: &Appearance) -> bool {
    opacity == 1.0
        && blend == vectorcraft_color::BlendMode::Normal
        && matches!(appearance.fill_paint(), vectorcraft_color::Paint::None | vectorcraft_color::Paint::Solid { .. })
        && matches!(appearance.stroke_paint(), vectorcraft_color::Paint::None)
}

/// Does a reading with `tracked` spaces in each gap put spaces in a gap where `plain` has none, and leave
/// no more than half of the gaps without spaces? Then few of its gaps show its tracking alone.
fn adds_spaces_widely(plain: &[usize], tracked: &[usize]) -> bool {
    let joined = tracked.iter().filter(|spaces| **spaces == 0).count();
    2 * joined <= tracked.len() && plain.iter().zip(tracked).any(|(plain, tracked)| *plain == 0 && *tracked > 0)
}

/// The tracking Retype sets, in 1/1000 em.
const TRACKING: std::ops::RangeInclusive<f64> = -1000.0..=10000.0;

/// The lower median of the finite values of `v`, or the upper one when `upper`; None for fewer
/// than two.
fn median(mut v: Vec<f64>, upper: bool) -> Option<f64> {
    v.retain(|x| x.is_finite());
    if v.len() < 2 {
        return None;
    }
    v.sort_by(f64::total_cmp);
    v.get(if upper { v.len() / 2 } else { (v.len() - 1) / 2 }).copied()
}

/// Tracking `t` rounded to a whole number when it is within 0.05 of one.
fn round_tracking(t: f64) -> f64 {
    if (t - t.round()).abs() < 0.05 { t.round() } else { t }
}

/// The first of `matches` that type `t` (at `size`) does not draw as the outlines did: another
/// glyph (a substitution the font makes) or the same glyph elsewhere (tracking, manual spacing,
/// more space than whole spaces make); `None` when the type draws every glyph in its place.
fn first_mismatch(t: &TextObject, matches: &[GlyphMatch], size: f64, slack: f64) -> Option<usize> {
    first_mismatch_in(t.xf, &lay_out(t), matches, size, slack)
}

fn first_mismatch_in(xf: Affine, layout: &TextLayout, matches: &[GlyphMatch], size: f64, slack: f64) -> Option<usize> {
    let mut drawn = layout.glyphs.iter().filter(|g| !g.outline.elements().is_empty());
    // With a tolerance, a near-matched glyph, or any glyph of a line whose first glyph is one,
    // may sit that much further (as a fraction of the size) from where the type draws it.
    let first_exact = matches.first().is_none_or(|f| f.exact);
    for (k, m) in matches.iter().enumerate() {
        let Some(g) = drawn.next() else { return Some(k) };
        let tol = (size * (0.01 + if m.exact && first_exact { 0.0 } else { slack })).max(0.01);
        let at = xf * (g.xf * Point::ORIGIN);
        if g.font_id != m.face.id() || g.gid != m.gid || at.distance(m.origin) > tol {
            return Some(k);
        }
        // The type sets the glyph at its line's size and turn, which may differ from the glyph's
        // own: the glyph drawn so must still lie within the tolerance of the shape (its center
        // within the same distance as its origin).
        if !(m.exact && first_exact) {
            let (shape, moved) = set_apart(xf, g, m);
            // An exact match's own leftover is within the exact matcher's reach, not the tolerance.
            let own = if m.exact { 0.0 } else { m.pose_residual };
            if own.hypot(shape) > slack + 1e-9 || moved > tol {
                return Some(k);
            }
        }
    }
    // Ink the outlines did not have: the last glyph is where it went wrong.
    drawn.next().map(|_| matches.len().saturating_sub(1))
}

/// How glyph `g`, drawn with the object transform `xf`, differs from glyph `m` in the size, turn
/// and place `m` was matched in. The first value bounds, whatever points the outline is sampled at, the root
/// mean square distance between the two outlines' points about their center, relative to the
/// root mean square distance of `m`'s points from that center (the measure of near matches'
/// leftover distance): the largest stretch of the change from `m`'s size and turn to the drawn
/// one, which for a change of size and turn alone is that distance exactly. The second is how far
/// apart the two draw the center of the glyph's bounding box. Both are infinite when they cannot
/// be measured.
fn set_apart(xf: Affine, g: &vectorcraft_text::PositionedGlyph, m: &GlyphMatch) -> (f64, f64) {
    let (sin, cos) = m.angle.sin_cos();
    let matched = kurbo::Affine::new([m.scale * cos, m.scale * sin, -m.scale * sin, m.scale * cos, m.origin.x, m.origin.y]);
    let (gd, md) = (g.xf.determinant(), matched.determinant());
    if !gd.is_finite() || gd.abs() < 1e-12 || !md.is_finite() || md.abs() < 1e-12 {
        return (f64::INFINITY, f64::INFINITY);
    }
    let drawn = xf * g.xf;
    // The change from the matched glyph to the drawn one, less the identity, without the move.
    let [a, b, c, d, _, _] = (drawn * matched.inverse()).as_coeffs();
    let (a, d) = (a - 1.0, d - 1.0);
    // The largest singular value of [[a, c], [b, d]].
    let (p, q) = ((a * a + b * b + c * c + d * d) / 2.0, a * d - b * c);
    let shape = (p + (p * p - q * q).max(0.0).sqrt()).sqrt();
    // The center of the glyph's box, in font units.
    let center = g.xf.inverse() * kurbo::Shape::bounding_box(&g.outline).center();
    let moved = (drawn * center).distance(matched * center);
    let finite = |v: f64| if v.is_finite() { v } else { f64::INFINITY };
    (finite(shape), finite(moved))
}

/// The most glyphs [`verified`] measures the tracking of after a split.
const MEASURE_SPAN: usize = 32;

/// One part of shape `id`, by the glyph it matched (face, glyph, origin, turn and scale): the parts
/// of a compound path share its id.
type PartKey = (NodeId, u32, u32, [u64; 4]);

fn part_key(id: NodeId, m: &GlyphMatch) -> PartKey {
    (id, m.face.id(), m.gid, [m.origin.x.to_bits(), m.origin.y.to_bits(), m.angle.to_bits(), m.scale.to_bits()])
}

/// `lines` checked against their own layout: a line splits where its type stops drawing the
/// outlines, and a glyph its type cannot draw even on its own stays an outline (`unmatched`).
/// `spacing` holds, for a part of a shape read as a combining mark, the other character that part
/// is. The glyphs laid out are bounded by a multiple of the number of glyphs.
fn verified(
    lines: Vec<Line>,
    system_layout: bool,
    spacing: &std::collections::HashMap<PartKey, GlyphMatch>,
    unmatched: &mut Vec<NodeId>,
) -> Vec<Line> {
    // Glyphs laid out in all, at most: past it, the glyphs left unchecked stay outlines.
    let mut budget = lines.iter().map(|l| l.pieces.len()).sum::<usize>().saturating_mul(16).saturating_add(256);
    // Measuring the tracking of the glyphs after a split has a budget of its own, so it cannot
    // leave glyphs unchecked; past it they keep no tracking. Each measure takes the glyphs to
    // rebuild the rest and the characters it lays out (see [`Line::tracked`]); the budget covers
    // one measure of each whole line, as `retype` gives the first, and the glyph checks' budget.
    // The glyphs measured again after splits are limited apart from it, at six times the glyphs
    // each measure reads from half as much again as the glyph checks' budget.
    let mut remeasured = budget.saturating_add(budget / 2);
    let mut track_budget =
        lines.iter().map(|l| l.text.chars().count().saturating_add(l.pieces.len().saturating_mul(394))).fold(budget, usize::saturating_add);
    let mut todo: std::collections::VecDeque<Line> = lines.into();
    let mut out = vec![];
    while let Some(l) = todo.pop_front() {
        let n = l.pieces.len();
        // A combining mark goes with the character before it: a mark that a split left first on
        // a line becomes the other character its shape is (`spacing`), alone on a line, or else
        // stays an outline, and the line goes on from the glyph after it ([`new_line`] starts no
        // line with one).
        if l.matches.first().is_some_and(|m| vectorcraft_text::retype::is_combining_mark(m.ch)) {
            let first = l.pieces.first().copied();
            let alone = first.zip(l.matches.first()).and_then(|(id, mark)| spacing.get(&part_key(id, mark)).map(|m| reposed(&l, id, m)));
            if alone.is_none() {
                unmatched.extend(first);
            }
            if n > 1 {
                // The tracking was measured with the mark's gap in it: the rest is measured again
                // without it, from the same budgets as the rest after a split. A rest that starts
                // with a mark too is not measured here: its own pass leaves that mark out and
                // measures the glyphs after it.
                let measurable = n > 3 && remeasured >= (n - 1).saturating_mul(6) && track_budget >= (n - 1).saturating_mul(6);
                let rest = if l.matches.get(1).is_some_and(|m| vectorcraft_text::retype::is_combining_mark(m.ch)) {
                    l.part(1, n)
                } else if measurable {
                    remeasured = remeasured.saturating_sub((n - 1).saturating_mul(6));
                    track_budget = track_budget.saturating_sub(n - 1);
                    l.respaced(1, n, 0.0).map(|r| r.tracked(system_layout, &mut track_budget))
                } else if l.tracking == 0.0 {
                    l.part(1, n)
                } else {
                    l.respaced(1, n, 0.0)
                };
                match rest {
                    Some(rest) => todo.push_front(rest),
                    None => unmatched.extend(l.pieces.get(1..).unwrap_or_default().iter().copied()),
                }
            }
            // Checked before the rest, so the lines keep the outlines' order.
            if let Some(alone) = alone {
                todo.push_front(alone);
            }
            continue;
        }
        // The line's type is laid out over a window from its start that doubles while the type
        // draws the window's glyphs as the outlines do, so finding where it stops costs about
        // twice the glyphs before that point, not the whole rest of the line each time.
        let mut w = 8usize;
        loop {
            let e = n.min(w);
            let Some(part) = l.part(0, e) else { break };
            let Some(left) = budget.checked_sub(e) else {
                // Unchecked glyphs stay outlines.
                unmatched.extend(l.pieces.iter().copied());
                break;
            };
            budget = left;
            match part.first_mismatch(&part.probe(system_layout)) {
                // The whole line is drawn as it was: one object.
                None if e == n => {
                    out.push(part);
                    break;
                }
                None => w = w.saturating_mul(2),
                // Tracking that type does not set as the outlines are spaced: the line is
                // checked again without it.
                Some(k) if l.tracking != 0.0 && k < 2 => {
                    match l.respaced(0, n, 0.0) {
                        Some(p) => todo.push_front(p),
                        None => unmatched.extend(l.pieces.iter().copied()),
                    }
                    break;
                }
                // A single glyph its type cannot draw as it was stays an outline.
                Some(0) if n == 1 => {
                    unmatched.extend(l.pieces.first().copied());
                    break;
                }
                // The glyphs before the mismatch, then the rest, each checked as a line of its
                // own: the type before the mismatch may draw otherwise without what follows it (a
                // font can place a glyph by the glyph after it), and the first glyph on its own
                // may still be drawn as it was (a contextual form changed it in the line).
                Some(k) => {
                    let k = k.max(1);
                    let rest = rest_after_split(&l, k, system_layout, &mut budget, &mut remeasured, &mut track_budget);
                    match rest {
                        Some(r) => todo.push_front(r),
                        None => unmatched.extend(l.pieces.get(k..).unwrap_or_default().iter().copied()),
                    }
                    todo.extend_front_parts(&l, [(0, k)]);
                    break;
                }
            }
        }
    }
    out
}

/// The rest of `l` from glyph `k` (at least 1) after [`verified`] splits it there. The rest takes
/// the tracking its own glyphs are spaced by, while the budgets for measuring it last and when type
/// draws its first glyph as it was, followed by the next two (else that glyph splits off first, and
/// the tracking is measured from the next one); past it, an untracked line's rest keeps its text as
/// it is. The tracking is measured from the rest's first [`MEASURE_SPAN`] glyphs at most, and the
/// glyphs after them follow at that tracking, so each split costs the same however long the rest
/// is, and splits at irregular gaps early in a line leave the budget for a long evenly tracked run
/// after them. A gap after the glyphs measured reads as spaces only when they fit it better than
/// the joined pair does, as in the glyphs measured: laying those pairs out is set aside from
/// `track_budget` before the tracking is measured, and without enough for both the rest is not
/// measured.
fn rest_after_split(l: &Line, k: usize, system_layout: bool, budget: &mut usize, remeasured: &mut usize, track_budget: &mut usize) -> Option<Line> {
    let n = l.pieces.len();
    let span = (n - k).min(MEASURE_SPAN);
    let more = n - k - span;
    // What [`Line::pair_steps`] takes for the last glyph measured and the glyphs after it.
    let pairs = if more > 0 { more.saturating_add(1).saturating_mul(3) } else { 0 };
    // A measure takes at least six times the glyphs it reads from each budget.
    let measurable = n - k >= 3 && *remeasured >= span.saturating_mul(6) && *track_budget >= span.saturating_mul(6).saturating_add(pairs);
    let first_drawn = measurable && {
        *budget = budget.saturating_sub(3);
        l.respaced(k, k + 3, l.tracking).is_some_and(|p| p.first_mismatch(&p.probe(system_layout)) != Some(0))
    };
    if !first_drawn {
        return if l.tracking == 0.0 { l.part(k, n) } else { l.respaced(k, n, 0.0) };
    }
    // Rebuilding the glyphs measured takes them from the budget.
    *remeasured = remeasured.saturating_sub(span.saturating_mul(6));
    *track_budget = track_budget.saturating_sub(span).saturating_sub(pairs);
    let mut pair_budget = pairs;
    // The characters the rest's tracking applies to: its glyphs and the spaces between them (a
    // space before glyph `at` follows glyph `at - 1`).
    let reach = l
        .text
        .chars()
        .scan(0usize, |glyph, c| {
            let at = *glyph;
            *glyph += usize::from(c != ' ');
            Some(if c == ' ' { at > k } else { at >= k })
        })
        .filter(|kept| *kept)
        .count()
        .max(n - k);
    let mut r = l.respaced(k, k + span, 0.0)?.tracked_reaching(system_layout, track_budget, reach);
    // Tracking that leaves a space under half its advance: the gaps alone do not show the spaces
    // past the glyphs measured (only the kerning a space breaks may), so the whole rest is measured
    // while the budget lasts.
    let space = space_advance(&r.face) * r.scale;
    if more > 0
        && space + r.tracking_pt() < space / 2.0
        && *remeasured >= (n - k).saturating_mul(6)
        && track_budget.saturating_add(pair_budget) >= (n - k).saturating_mul(6)
        && let Some(whole) = l.respaced(k, n, 0.0)
    {
        *remeasured = remeasured.saturating_sub((n - k).saturating_mul(6));
        *track_budget = track_budget.saturating_add(pair_budget).saturating_sub(n - k);
        return Some(whole.tracked(system_layout, track_budget));
    }
    // The glyphs after those measured follow at that tracking.
    let steps = match more {
        0 => vec![],
        _ => l.matches.get(k + span - 1..).and_then(|ms| r.pair_steps(ms, system_layout, &mut pair_budget)).unwrap_or_default(),
    };
    for (j, (id, m)) in l.pieces.iter().zip(&l.matches).skip(k + span).enumerate() {
        r.push_joined(*id, m, steps.get(j).copied());
    }
    Some(r)
}

#[cfg(not(test))]
fn max_wrap_work() -> usize {
    MAX_WRAP_WORK
}

#[cfg(test)]
thread_local! {
    /// [`MAX_WRAP_WORK`], lowered by tests on their own thread.
    static WRAP_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_WRAP_WORK) };
}

#[cfg(test)]
fn max_wrap_work() -> usize {
    WRAP_LIMIT.with(|c| c.get())
}

#[cfg(test)]
thread_local! {
    /// The glyphs [`lay_out`] laid out on this thread.
    static GLYPHS_LAID_OUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Type `t` laid out, for a check of where it draws its glyphs.
fn lay_out(t: &TextObject) -> vectorcraft_text::TextLayout {
    let lay = vectorcraft_text::layout(FontDb::global(), t);
    #[cfg(test)]
    GLYPHS_LAID_OUT.with(|n| n.set(n.get().saturating_add(lay.glyphs.len())));
    lay
}

/// Auto-aligned right-to-left point text anchors its right edge, away from the first drawn glyph.
fn align_rtl_point(xf: Affine, layout: &TextLayout, matches: &[GlyphMatch]) -> Affine {
    if layout.lines.first().is_some_and(|line| line.rtl) {
        return align_first_glyph(xf, layout, matches);
    }
    xf
}

fn align_first_glyph(xf: Affine, layout: &TextLayout, matches: &[GlyphMatch]) -> Affine {
    if let (Some(glyph), Some(matched)) = (layout.glyphs.iter().find(|g| !g.outline.elements().is_empty()), matches.first()) {
        let drawn = xf * (glyph.xf * Point::ORIGIN);
        return Affine::translate(matched.origin - drawn) * xf;
    }
    xf
}

/// Lines farther apart than this many times their size do not join into one object.
const MAX_LEADING: f64 = 3.0;

/// What Retype makes: one type object and the shapes it replaces.
struct Made {
    t: TextObject,
    /// For area type, the point type that also draws the glyphs in place: the type kept when
    /// Text Wrap objects above it change the area type's layout.
    point: Option<TextObject>,
    /// The glyphs the type must draw, in order.
    matches: Vec<GlyphMatch>,
    pieces: Vec<NodeId>,
    text: String,
    face: Arc<vectorcraft_text::FontFace>,
    size: f64,
    /// The tolerance near matches were taken with ([`Line::slack`]).
    slack: f64,
    tracking: f64,
    /// The leading set on the type: None for Auto or a single line.
    leading: Option<f64>,
    opacity: f32,
    blend: vectorcraft_color::BlendMode,
    /// The placed image the glyphs are letters of ([`Line::image`]): the type goes above it.
    image: Option<NodeId>,
}

impl Made {
    fn line(l: &Line, system_layout: bool) -> Made {
        Made {
            t: l.text_object(system_layout),
            point: None,
            matches: l.matches.clone(),
            pieces: l.pieces.clone(),
            text: l.text.clone(),
            face: l.face.clone(),
            size: l.size(),
            slack: l.slack,
            tracking: l.tracking,
            leading: None,
            opacity: l.opacity,
            blend: l.blend,
            image: l.image,
        }
    }
}

/// Set distinct sampled fills on one already verified image text line. Spaces keep the preceding
/// glyph's fill. Minor color differences from antialiasing or compression leave the pooled color.
fn apply_image_ink(text: &mut TextObject, fills: &[Option<Paint>]) {
    let [original] = text.runs.as_slice() else { return };
    let same_ink = |a: &Paint, b: &Paint| {
        a.color().zip(b.color()).map_or(a == b, |(a, b)| a.to_rgb().into_iter().zip(b.to_rgb()).all(|(a, b)| (a - b).abs() <= 6.0 / 255.0))
    };
    let Some(first) = fills.iter().flatten().next() else { return };
    if fills.iter().flatten().all(|fill| same_ink(fill, &original.style.fill)) {
        return;
    }
    let mut fills = fills.iter();
    let mut runs: Vec<TextRun> = Vec::new();
    let mut fill = first;
    for ch in original.text.chars() {
        if ch != ' ' {
            let Some(next) = fills.next() else { return };
            fill = next.as_ref().unwrap_or(&original.style.fill);
        }
        if let Some(last) = runs.last_mut().filter(|last| same_ink(&last.style.fill, fill)) {
            last.text.push(ch);
        } else {
            let mut style = original.style.clone();
            style.fill = fill.clone();
            runs.push(TextRun::new(ch.to_string(), style));
        }
    }
    if fills.next().is_none() && !runs.is_empty() {
        text.runs = runs;
    }
}

/// The alignments lines can share, in the order one is chosen: their starts, their ends, their
/// centers.
const ALIGNS: [vectorcraft_doc::Justify; 3] = [vectorcraft_doc::Justify::Left, vectorcraft_doc::Justify::Right, vectorcraft_doc::Justify::Center];

/// A run of lines that may become one object: lines after the first, each one leading further
/// across, in the same group, paint, transparency, font, size, turn and tracking, lined up alike.
struct Block {
    lines: Vec<Line>,
    /// The mean distance between baselines, from the first line's to the last line's.
    leading: f64,
    /// Which of [`ALIGNS`] every line so far shares.
    aligns: [bool; 3],
    /// The tracking of the first line that has one ([`Block::spaced`]).
    tracking: Option<f64>,
}

impl Block {
    fn new(l: Line) -> Block {
        let tracking = Block::spaced(&l).then_some(l.tracking);
        Block { lines: vec![l], leading: 0.0, aligns: [true; 3], tracking }
    }

    /// Does line `l` have a tracking of its own? A line of fewer than three glyphs that kept no
    /// tracking has no gaps to measure it by ([`Line::tracked`]): it takes the block's.
    fn spaced(l: &Line) -> bool {
        l.pieces.len() >= 3 || l.tracking != 0.0
    }

    /// Add `l` when it continues the block; `l` back when it does not. `follows` tells whether the
    /// shape `l` starts with comes right after the block's last shape, with nothing between them
    /// in paint order.
    fn take(&mut self, l: Line, follows: impl Fn(NodeId, NodeId) -> bool) -> Option<Line> {
        let (Some(first), Some(prev)) = (self.lines.first(), self.lines.last()) else { return Some(l) };
        let (Some(a), Some(b)) = (prev.pieces.last(), l.pieces.first()) else { return Some(l) };
        let size = first.size();
        let tol = (size * 0.01).max(0.01);
        // Matched runs from an image stay separate objects.
        let same = follows(*a, *b)
            && l.image.is_none()
            && first.image.is_none()
            && l.parent == first.parent
            && l.appearance == first.appearance
            && l.opacity == first.opacity
            && l.blend == first.blend
            && l.face.id() == first.face.id()
            && l.slack == first.slack
            && (l.scale - first.scale).abs() <= first.scale * 1e-4
            && ((l.angle - first.angle + PI).rem_euclid(TAU) - PI).abs() < 1e-5
            // The lines' estimates may differ a little; the layout check decides.
            && (!Block::spaced(&l) || self.tracking.is_none_or(|t| (l.tracking - t).abs() < 1.0))
            // Lines whose ink overlaps, or a gradient spanning them, would paint otherwise as one.
            && paints_as_one(first);
        if !same {
            return Some(l);
        }
        // Across the lines, down from the first line's baseline.
        let across = Vec2::new(-first.angle.sin(), first.angle.cos());
        let down = (l.origin - first.origin).dot(across);
        let n = self.lines.len() as f64;
        // The mean distance between the baselines so far, which this line's must continue.
        let leading = if self.lines.len() == 1 { down } else { self.leading };
        // A quarter of the size is the least leading; the outlines' positions are rounded.
        if !(leading >= size * 0.25 * (1.0 - 1e-6) && leading <= size * MAX_LEADING) || (down - n * leading).abs() > tol {
            return Some(l);
        }
        let leading = down / n;
        let (s0, e0) = first.span_from(first.origin);
        let (s, e) = l.span_from(first.origin);
        let fits = [(s - s0).abs() <= tol, (e - e0).abs() <= tol, ((s + e) - (s0 + e0)).abs() * 0.5 <= tol];
        let aligns = [self.aligns[0] && fits[0], self.aligns[1] && fits[1], self.aligns[2] && fits[2]];
        if !aligns.contains(&true) {
            return Some(l);
        }
        self.leading = leading;
        self.aligns = aligns;
        if self.tracking.is_none() && Block::spaced(&l) {
            self.tracking = Some(l.tracking);
        }
        self.lines.push(l);
        None
    }

    /// The block as one area type object when type draws every glyph in its place as area type,
    /// else as one point type object when that does. When neither does, the lines before the line
    /// of the first glyph the type moves are made again as a block, and the lines from that one on
    /// are joined again ([`blocks`]); the first line on its own stays one object. Area type whose
    /// frame would reach past [`crate::MAX_COORD`] stays point type, and point type whose bounds
    /// would stays one object per line. Each try takes six times the
    /// block's glyphs from `budget` (point and area type are each laid out, measured and checked);
    /// without enough left, each line is one object.
    fn made(self, system_layout: bool, budget: &mut usize) -> Vec<Made> {
        let single = |lines: &[Line]| lines.iter().map(|l| Made::line(l, system_layout)).collect::<Vec<_>>();
        let (Some(first), true) = (self.lines.first(), self.lines.len() > 1) else { return single(&self.lines) };
        let Some(justify) = ALIGNS.iter().zip(self.aligns).find(|(_, ok)| *ok).map(|(j, _)| *j) else { return single(&self.lines) };
        let glyphs = self.lines.iter().map(|l| l.pieces.len()).fold(0usize, usize::saturating_add);
        let Some(left) = budget.checked_sub(glyphs.saturating_mul(6)) else { return single(&self.lines) };
        *budget = left;
        let mut all = first.clone();
        all.tracking = self.tracking.unwrap_or(first.tracking);
        all.text = self.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
        let mut t = all.probe(system_layout);
        t.para.justify = justify;
        let size = first.size();
        let mut set_leading = None;
        if let Some(r) = t.runs.first_mut() {
            // The leading that puts the last baseline where the last line's is: Auto when Auto
            // does, else the mean distance between baselines, to a thousandth of a point (as
            // typed leading is) when that still puts the last baseline in place.
            let gaps = self.lines.len().saturating_sub(1) as f64;
            let across = Vec2::new(-first.angle.sin(), first.angle.cos());
            let span = self.lines.last().map_or(0.0, |l| (l.origin - first.origin).dot(across));
            if (t.para.effective_leading(&r.style) * gaps - span).abs() > size * 1e-4 {
                let exact = span / gaps;
                let rounded = (exact * 1000.0).round() / 1000.0;
                let leading = if ((rounded - exact) * gaps).abs() <= size * 1e-4 { rounded } else { exact };
                r.style.leading = Some(leading);
                set_leading = Some(leading);
            }
        }
        let matches: Vec<GlyphMatch> = self.lines.iter().flat_map(|l| l.matches.iter().cloned()).collect();
        // Aligned at its end or center, point type starts its first line elsewhere: the type moves
        // so its first glyph is where the first outline is.
        let lay = lay_out(&t);
        t.xf = align_first_glyph(t.xf, &lay, &matches);
        super::typecmd::refresh_bounds(&mut t);
        if let Some(k) = first_mismatch(&t, &matches, size, first.slack) {
            // The line that holds glyph `k`.
            let mut seen = 0usize;
            let at = self.lines.iter().position(|l| {
                seen = seen.saturating_add(l.pieces.len());
                k < seen
            });
            let Block { mut lines, leading, aligns, .. } = self;
            let rest = lines.split_off(at.unwrap_or(0).clamp(1, lines.len()));
            let mut out = if lines.len() > 1 {
                let tracking = lines.iter().find(|l| Block::spaced(l)).map(|l| l.tracking);
                Block { lines, leading, aligns, tracking }.made(system_layout, budget)
            } else {
                single(&lines)
            };
            // The lines of the rest followed each other in the block.
            out.extend(blocks(rest, |_, _| true, system_layout, budget));
            return out;
        }
        // The edit is refused when an object's bounds reach past the coordinate limit. A turned
        // block's box can reach a corner that none of its lines does: the lines then stay apart.
        let in_range =
            |t: &TextObject| Node::new(NodeId(0), NodeKind::Text(Box::new(t.clone()))).geometric_bounds().is_none_or(crate::sanity::rect_in_range);
        if !in_range(&t) {
            return single(&self.lines);
        }
        let mut area = t.clone();
        super::typemenu::point_to_area(&mut area);
        let mut point = None;
        if in_range(&area) && first_mismatch(&area, &matches, size, first.slack).is_none() {
            point = Some(std::mem::replace(&mut t, area));
        }
        vec![Made {
            t,
            point,
            matches,
            pieces: self.lines.iter().flat_map(|l| l.pieces.iter().copied()).collect(),
            text: all.text,
            face: first.face.clone(),
            size,
            slack: first.slack,
            tracking: all.tracking,
            leading: set_leading,
            opacity: first.opacity,
            blend: first.blend,
            image: first.image,
        }]
    }
}

/// A line of two untracked glyphs has one gap, too few to measure a tracking by
/// ([`Line::tracked`]). It is set at the tracking of the nearest tracked line of the same font,
/// size and turn, so the layout check ([`verified`]) tries it as that line is set: the check falls
/// back to the line untracked, and then splits it, when the pair is not spaced so. A pair that
/// untracked type already draws in place keeps its text, and negative tracking goes only to a pair
/// that paints the same as one object ([`paints_as_one`]).
fn share_tracking(lines: &mut [Line], system_layout: bool) {
    for i in 0..lines.len() {
        let Some(l) = lines.get(i).filter(|l| l.pieces.len() == 2 && l.tracking == 0.0) else { continue };
        if l.first_mismatch(&l.probe(system_layout)).is_none() {
            continue;
        }
        let like = |o: &Line| {
            o.tracking != 0.0
                && o.parent == l.parent
                && o.image == l.image
                && o.face.id() == l.face.id()
                && (o.scale - l.scale).abs() <= l.scale * 1e-4
                && ((o.angle - l.angle + PI).rem_euclid(TAU) - PI).abs() < 1e-5
        };
        let nearest = lines.iter().enumerate().filter(|(_, o)| like(o)).min_by_key(|(j, _)| j.abs_diff(i)).map(|(_, o)| o.tracking);
        if let Some(p) = nearest.filter(|t| *t > 0.0 || paints_as_one(l)).and_then(|t| l.respaced(0, 2, t)) {
            lines[i] = p;
        }
    }
}

/// `lines`, in paint order, as the objects Retype makes: runs of lines that stack as the lines of
/// one paragraph do become one object ([`Block`]). `follows(a, b)`: shape `b` comes right after
/// shape `a`, or is `a`, with nothing between them in paint order. `budget`: see [`Block::made`].
fn blocks(lines: Vec<Line>, follows: impl Fn(NodeId, NodeId) -> bool, system_layout: bool, budget: &mut usize) -> Vec<Made> {
    let mut out = vec![];
    let mut block: Option<Block> = None;
    for l in lines {
        let l = match block.as_mut() {
            Some(b) => match b.take(l, &follows) {
                None => continue,
                Some(l) => l,
            },
            None => l,
        };
        if let Some(b) = block.take() {
            out.extend(b.made(system_layout, budget));
        }
        block = Some(Block::new(l));
    }
    if let Some(b) = block {
        out.extend(b.made(system_layout, budget));
    }
    out
}

/// Puts parts of a line at the front of the work list, in order.
trait FrontParts {
    fn extend_front_parts<const N: usize>(&mut self, l: &Line, ranges: [(usize, usize); N]);
}

impl FrontParts for std::collections::VecDeque<Line> {
    fn extend_front_parts<const N: usize>(&mut self, l: &Line, ranges: [(usize, usize); N]) {
        for (a, b) in ranges.into_iter().rev() {
            if let Some(p) = l.part(a, b) {
                self.push_front(p);
            }
        }
    }
}

fn space_advance(face: &vectorcraft_text::FontFace) -> f64 {
    face.mapped_chars().iter().find(|(c, _)| *c == ' ').map(|(_, g)| face.advance(*g)).unwrap_or(0.0)
}

/// Add shape `pc` to line `l` when one of its candidate glyphs `cands`, in one of its poses,
/// continues it (one shape can be several glyphs, and a glyph that looks the same turned fits in
/// more than one pose). A line of one shape may turn to another of that shape's candidates to take
/// the next one: an L or a turned L half round, an I upright or upside down, and the glyph after it
/// tells which. Whether it was added.
fn join(l: &mut Line, pc: &Piece, cands: &[GlyphMatch]) -> bool {
    let fits = |l: &Line| cands.iter().flat_map(|c| c.poses()).find(|mp| l.continues(pc, mp));
    if let Some(mp) = fits(l) {
        l.push(pc.id, &mp);
        return true;
    }
    let &[id] = l.pieces.as_slice() else { return false };
    for fp in alternative_poses(l) {
        let mut turned = reposed(l, id, &fp);
        if let Some(mp) = fits(&turned) {
            turned.push(pc.id, &mp);
            *l = turned;
            return true;
        }
    }
    false
}

/// Alternative poses that can start a line of one shape.
fn alternative_poses(l: &Line) -> Vec<GlyphMatch> {
    let ([_], [current]) = (l.pieces.as_slice(), l.matches.as_slice()) else { return Vec::new() };
    l.first_cands
        .iter()
        .flat_map(|c| c.poses())
        .filter(|fp| !(fp.gid == current.gid && fp.face.id() == current.face.id() && fp.angle == current.angle))
        // No line starts with a combining mark (see [`new_line`]).
        .filter(|fp| !vectorcraft_text::retype::is_combining_mark(fp.ch))
        .collect()
}

/// Line `l`'s group, paint and transparency with glyph `m` (shape `id`) alone on it.
fn reposed(l: &Line, id: NodeId, m: &GlyphMatch) -> Line {
    let dir = Vec2::new(m.angle.cos(), m.angle.sin());
    Line {
        pieces: vec![id],
        tracking: 0.0,
        matches: vec![m.clone()],
        first_cands: l.first_cands.clone(),
        text: m.ch.to_string(),
        face: m.face.clone(),
        scale: m.scale,
        angle: m.angle,
        origin: m.origin,
        end: m.origin + dir * (m.face.advance(m.gid) * m.scale),
        appearance: l.appearance.clone(),
        parent: l.parent,
        opacity: l.opacity,
        blend: l.blend,
        slack: l.slack,
        image: l.image,
    }
}

/// A new line of shape `pc` alone, as the first of its candidate glyphs `cands` that is not a
/// combining mark (none: `None`), with near matches taken at tolerance `slack`. No line starts
/// with a mark: a mark combines with the character before it.
fn new_line(pc: &Piece, cands: &[GlyphMatch], slack: f64) -> Option<Line> {
    let m = cands.iter().find(|m| !vectorcraft_text::retype::is_combining_mark(m.ch))?;
    let dir = Vec2::new(m.angle.cos(), m.angle.sin());
    Some(Line {
        pieces: vec![pc.id],
        tracking: 0.0,
        matches: vec![m.clone()],
        first_cands: cands.to_vec(),
        text: m.ch.to_string(),
        face: m.face.clone(),
        scale: m.scale,
        angle: m.angle,
        origin: m.origin,
        end: m.origin + dir * (m.face.advance(m.gid) * m.scale),
        appearance: pc.appearance.clone(),
        parent: pc.parent,
        opacity: pc.opacity,
        blend: pc.blend,
        slack,
        image: pc.image,
    })
}

/// `type.retype`'s `fonts` param: the family names it lists.
fn fonts_param(p: &Value) -> Result<Vec<String>> {
    const C: &str = "type.retype";
    match p.get("fonts") {
        None => Ok(vec![]),
        Some(Value::Array(a)) => {
            a.iter().map(|v| v.as_str().map(str::to_owned).ok_or_else(|| bad(C, "fonts must be a list of family names"))).collect()
        }
        Some(_) => Err(bad(C, "fonts must be a list of family names")),
    }
}

/// `type.retype`'s `tolerance` param: 0 (exact matches only) when omitted.
fn tolerance_param(p: &Value) -> Result<f64> {
    const C: &str = "type.retype";
    match p.get("tolerance") {
        None => Ok(0.0),
        Some(v) => match v.as_f64() {
            Some(t) if (0.0..=vectorcraft_text::retype::MAX_TOLERANCE).contains(&t) => Ok(t),
            _ => Err(bad(C, "tolerance must be a number from 0 to 0.05")),
        },
    }
}

/// The shapes in the selected `roots` of `d`, in paint order, and whether shapes past the limits were
/// left out; an error when they hold none.
fn outline_pieces(d: &Document, roots: &[NodeId]) -> Result<(Vec<Piece>, bool)> {
    let mut pieces = vec![];
    let (mut barrier, mut truncated) = (true, false);
    for r in roots {
        if let Some(n) = d.node(*r) {
            collect(n, d.parent_of(*r), 0, &mut barrier, &mut truncated, &mut pieces);
        }
    }
    if pieces.is_empty() {
        return Err(EngineError::Other("Retype: select outlined text (paths or compound paths)".into()));
    }
    Ok((pieces, truncated))
}

/// The lines, by index, to drop so that no shape of several glyphs becomes type in part: each line
/// is given by the shapes it sets, one per glyph, and `glyphs_of` says how many glyphs a shape
/// is. A line setting a glyph of a shape not all of whose glyphs are set goes, and then so do the
/// lines setting the other glyphs of the shapes it held.
fn partial_lines(lines: &[Vec<NodeId>], glyphs_of: &std::collections::HashMap<NodeId, usize>) -> std::collections::HashSet<usize> {
    let mut dropped = std::collections::HashSet::new();
    loop {
        let mut set: std::collections::HashMap<NodeId, usize> = std::collections::HashMap::new();
        for (_, l) in lines.iter().enumerate().filter(|(i, _)| !dropped.contains(i)) {
            for id in l {
                *set.entry(*id).or_default() += 1;
            }
        }
        let partial: std::collections::HashSet<NodeId> =
            set.iter().filter(|(id, n)| glyphs_of.get(*id).is_some_and(|want| *n < want)).map(|(id, _)| *id).collect();
        let before = dropped.len();
        for (i, l) in lines.iter().enumerate() {
            if l.iter().any(|id| partial.contains(id)) {
                dropped.insert(i);
            }
        }
        if dropped.len() == before {
            return dropped;
        }
    }
}

/// Each lone one-contour glyph ([`Line::lone_one_contour`]) and the united shapes on lines beside it.
/// Letters read together from a united shape count as lettering even when their outlines overlap.
fn lone_pieces(lines: &[Line], united: &std::collections::HashSet<NodeId>, slack: f64) -> std::collections::HashMap<NodeId, Vec<Vec<NodeId>>> {
    let (lettering, others): (Vec<&Line>, Vec<&Line>) = lines.iter().partition(|l| l.pieces.iter().any(|id| united.contains(id)));
    let mut lone = std::collections::HashMap::<_, Vec<_>>::new();
    for line in others.into_iter().filter(|l| l.image.is_none()) {
        let ids = line.lone_one_contour();
        if ids.is_empty() {
            continue;
        }
        let neighbors: Vec<_> =
            lettering.iter().filter(|u| u.beside(line, slack)).flat_map(|u| u.pieces.iter().copied()).filter(|id| united.contains(id)).collect();
        for id in ids {
            lone.entry(id).or_default().push(neighbors.clone());
        }
    }
    lone
}

/// Takes the lines numbered in `dropped` out of `lines`, their shapes being `unmatched` then.
fn drop_lines(lines: &mut Vec<Line>, dropped: &std::collections::HashSet<usize>, unmatched: &mut Vec<NodeId>) {
    let mut k = 0;
    lines.retain(|l| {
        let keep = !dropped.contains(&k);
        k += 1;
        if !keep {
            unmatched.extend(l.pieces.iter().copied());
        }
        keep
    });
}

/// Drops incomplete compounds and lone outlines until each surviving line has what it needs.
fn drop_incomplete_lines(
    lines: &mut Vec<Line>,
    pieces: &[Piece],
    glyphs_of: &std::collections::HashMap<NodeId, usize>,
    lone_pieces: &std::collections::HashMap<NodeId, Vec<Vec<NodeId>>>,
    unmatched: &mut Vec<NodeId>,
) {
    let outlines = || pieces.iter().filter(|pc| pc.image.is_none());
    let check_lone = outlines().count() > 1 || outlines().any(|pc| glyphs_of.get(&pc.id).is_some_and(|n| *n > 1));
    loop {
        let ids: Vec<_> = lines.iter().map(|l| l.pieces.clone()).collect();
        drop_lines(lines, &partial_lines(&ids, glyphs_of), unmatched);
        if !check_lone {
            return;
        }
        let before = lines.len();
        let kept: std::collections::HashSet<NodeId> = lines.iter().flat_map(|l| l.pieces.iter().copied()).collect();
        lines.retain(|l| {
            let lone = match l.pieces.as_slice() {
                [id] => lone_pieces.get(id).is_some_and(|glyphs| glyphs.iter().any(|neighbors| !neighbors.iter().any(|id| kept.contains(id)))),
                _ => false,
            };
            if lone {
                unmatched.extend(l.pieces.iter().copied());
            }
            !lone
        });
        if lines.len() == before {
            return;
        }
    }
}

/// Glyph runs longer than this (in contour groups) are not tried when a shape is split.
const MAX_RUN: usize = 3;

/// Complete splits of one shape that one [`split_parts`] search (exact or near) checks the paint
/// of, at most. When none of them is accepted, that search leaves the shape whole.
const MAX_SPLIT_TRIES: usize = 32;

/// A shape of more contour groups than this is not split: it is matched whole only.
const MAX_SPLIT_GROUPS: usize = 256;

/// A shape of more contours than this is not split either, and its contours are not grouped.
const MAX_SPLIT_CONTOURS: usize = 512;

/// Contours of all the selected shapes one command groups, at most: the shapes past them are
/// matched whole only.
const MAX_SPLIT_TOTAL_CONTOURS: usize = 16_384;

/// A shape of more path elements than this is not split, and its contours are not grouped: 16
/// times the most a glyph may have ([`vectorcraft_text::retype::MAX_ELEMENTS`]).
const MAX_SPLIT_ELEMENTS: usize = 16 * vectorcraft_text::retype::MAX_ELEMENTS;

/// `path`'s contour groups when it is split into glyphs: none for fewer than two or more than
/// [`MAX_SPLIT_GROUPS`], for more than [`MAX_SPLIT_CONTOURS`] contours or [`MAX_SPLIT_ELEMENTS`]
/// path elements, and for more contours than `budget` holds. A path of two or more contours takes
/// them from `budget` when it is grouped.
fn split_groups(path: &BezPath, budget: &mut usize) -> Vec<BezPath> {
    split_groups_with_limit(path, budget).0
}

/// The groups and whether a compound path was left whole because of a splitting limit.
fn split_groups_with_limit(path: &BezPath, budget: &mut usize) -> (Vec<BezPath>, bool) {
    // Grouping copies the contours and compares every contour with every other: count first.
    let n = path.elements().iter().filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count();
    if n < 2 {
        return (vec![], false);
    }
    if n > MAX_SPLIT_CONTOURS || n > *budget || path.elements().len() > MAX_SPLIT_ELEMENTS {
        return (vec![], true);
    }
    *budget -= n;
    let groups = vectorcraft_text::retype::clusters(path);
    match groups.len() {
        0 | 1 => (vec![], false),
        n if n > MAX_SPLIT_GROUPS => (vec![], true),
        _ => (groups, false),
    }
}

/// The parts of shape `path` to match: the whole shape, or, when it is no glyph and holds several
/// contour `groups` ([`split_groups`]), runs of up to [`MAX_RUN`] groups in order, the longest that matches first (an i before a dotless i and a dot) among the runs after
/// which the rest of the groups can still be matched. Each part with its candidates; empty when
/// the shape matches nothing and its groups cannot all be matched. `find(path, part, near)` gives
/// a path's candidates: its `part` flag is set for a part of a split shape, whose contours Make
/// Compound Path may have turned the other way round, and its `near` flag allows near matches.
/// Exact matches come first: the whole shape, then its groups, then the whole shape nearly, then
/// its groups nearly. A split of several parts is kept only when `together(runs, near)` accepts the
/// paths of its runs (the parts, set one beside another, paint what the shape paints); `near` is
/// set when the parts were found by near matching.
fn parts<M>(
    path: &BezPath,
    groups: &[BezPath],
    find: &dyn Fn(&BezPath, bool, bool) -> Vec<M>,
    together: &dyn Fn(&[BezPath], bool) -> bool,
) -> Vec<Vec<M>> {
    let whole = find(path, false, false);
    if !whole.is_empty() {
        return vec![whole];
    }
    let exact = split_parts(groups, &|run| find(run, true, false), &|runs| together(runs, false));
    if !exact.is_empty() {
        return exact;
    }
    let whole = find(path, false, true);
    if !whole.is_empty() {
        return vec![whole];
    }
    split_parts(groups, &|run| find(run, true, true), &|runs| together(runs, true))
}

/// [`parts`] of a shape split into contour `groups`, each run's candidates from `find`; empty for
/// no groups, when the groups cannot all be matched and when `together` rejects every split of
/// several parts it is asked about. The complete splits are tried with the longest runs first,
/// then with the shortest runs, then the others in order, a longer run at an earlier group first.
/// `together` is asked about at most [`MAX_SPLIT_TRIES`] splits. `find` is asked about a run only
/// when the search reaches it, and about each run at most once, so at most [`MAX_RUN`] times per
/// group.
fn split_parts<M>(groups: &[BezPath], find: &dyn Fn(&BezPath) -> Vec<M>, together: &dyn Fn(&[BezPath]) -> bool) -> Vec<Vec<M>> {
    let g = groups.len();
    let mut s = Splits { groups, find, found: (0..g).map(|_| (0..MAX_RUN).map(|_| None).collect()).collect(), whole: vec![None; g] };
    // A split is the runs it takes, each as (start, number of groups).
    let mut first = vec![];
    if g == 0 || !s.extend(&mut first, false) {
        return vec![];
    }
    let runs_of =
        |split: &[(usize, usize)]| -> Vec<BezPath> { split.iter().map(|&(at, n)| groups.get(at..at + n).map(joined).unwrap_or_default()).collect() };
    let accepted = 'search: {
        if first.len() == 1 {
            break 'search Some(first);
        }
        // The shortest runs are looked up only once the longest are rejected.
        let mut shortest = vec![];
        let mut shortest_next = true;
        let mut rest = first.clone();
        let mut candidate = Some(first.clone());
        let mut tried = 0;
        while let Some(split) = candidate.take() {
            if tried == MAX_SPLIT_TRIES {
                break;
            }
            tried += 1;
            if together(&runs_of(&split)) {
                break 'search Some(split);
            }
            if std::mem::take(&mut shortest_next) && s.extend(&mut shortest, true) && shortest != first {
                candidate = Some(shortest.clone());
                continue;
            }
            candidate = loop {
                if !s.advance(&mut rest) {
                    break None;
                }
                if rest != shortest {
                    break Some(rest.clone());
                }
            };
        }
        None
    };
    let Some(split) = accepted else { return vec![] };
    let mut out = vec![];
    for (at, n) in split {
        let Some(Some(cands)) = s.found.get_mut(at).and_then(|f| f.get_mut(n.wrapping_sub(1))).map(Option::take) else { return vec![] };
        out.push(cands);
    }
    out
}

/// The state of one [`split_parts`] search: each run's candidates and whether the groups from each
/// start can all be matched, each found when the search first needs it.
struct Splits<'a, M> {
    groups: &'a [BezPath],
    find: &'a dyn Fn(&BezPath) -> Vec<M>,
    /// By start and length less one: the run's candidates, once looked up.
    found: Vec<Vec<Option<Vec<M>>>>,
    /// By start: whether the groups from there on can all be matched, once known.
    whole: Vec<Option<bool>>,
}

impl<M> Splits<'_, M> {
    /// Whether the run of `n` groups at `at` matches, looking it up the first time.
    fn matches(&mut self, at: usize, n: usize) -> bool {
        let Some(slot) = self.found.get_mut(at).and_then(|f| f.get_mut(n.wrapping_sub(1))) else { return false };
        if slot.is_none() {
            let cands = self.groups.get(at..at + n).map(|run| (self.find)(&joined(run))).unwrap_or_default();
            *slot = Some(cands);
        }
        slot.as_ref().is_some_and(|c| !c.is_empty())
    }

    /// Whether the groups from `at` on can all be matched. The search goes from `at` forward, the
    /// longest run first, and no start is searched twice, so it ends after at most [`MAX_RUN`]
    /// lookups and checks per group.
    fn completes(&mut self, at: usize) -> bool {
        let g = self.groups.len();
        if at >= g {
            return at == g;
        }
        if let Some(known) = self.whole.get(at).copied().flatten() {
            return known;
        }
        // From `at`: the starts still to settle, each with the run length to try next.
        let mut stack: Vec<(usize, usize)> = vec![(at, MAX_RUN.min(g - at))];
        while let Some(&(i, n)) = stack.last() {
            if self.whole.get(i).copied().flatten().is_some() {
                stack.pop();
                continue;
            }
            if n == 0 {
                if let Some(w) = self.whole.get_mut(i) {
                    *w = Some(false);
                }
                stack.pop();
                continue;
            }
            if let Some(top) = stack.last_mut() {
                top.1 = n - 1;
            }
            if !self.matches(i, n) {
                continue;
            }
            let next = i + n;
            match if next == g { Some(true) } else { self.whole.get(next).copied().flatten() } {
                Some(true) => {
                    if let Some(w) = self.whole.get_mut(i) {
                        *w = Some(true);
                    }
                    stack.pop();
                }
                Some(false) => {}
                None => {
                    // Settle `next` first, then try this run again.
                    if let Some(top) = stack.last_mut() {
                        top.1 = n;
                    }
                    stack.push((next, MAX_RUN.min(g - next)));
                }
            }
        }
        self.whole.get(at).copied().flatten() == Some(true)
    }

    /// Whether `n` groups at `at` are a run a complete split can take.
    fn fits(&mut self, at: usize, n: usize) -> bool {
        self.matches(at, n) && self.completes(at + n)
    }

    /// Takes `split` on to the last group, with the longest run that fits at each start (or, with
    /// `shortest`, the shortest); false when no run fits.
    fn extend(&mut self, split: &mut Vec<(usize, usize)>, shortest: bool) -> bool {
        let g = self.groups.len();
        let mut i = split.last().map_or(0, |&(at, n)| at + n);
        while i < g {
            let most = MAX_RUN.min(g - i);
            let lens: Vec<usize> = if shortest { (1..=most).collect() } else { (1..=most).rev().collect() };
            let Some(n) = lens.into_iter().find(|&n| self.fits(i, n)) else { return false };
            split.push((i, n));
            i += n;
        }
        true
    }

    /// Moves `split` on to the next complete split, in order: the runs before the last start where
    /// a shorter run fits kept, that shorter run, and the longest runs after it. False past the last.
    fn advance(&mut self, split: &mut Vec<(usize, usize)>) -> bool {
        while let Some((at, n)) = split.pop() {
            if let Some(m) = (1..n).rev().find(|&m| self.fits(at, m)) {
                split.push((at, m));
                return self.extend(split, false);
            }
        }
        false
    }
}

/// Contour groups joined into one path.
fn joined(run: &[BezPath]) -> BezPath {
    let mut p = BezPath::new();
    for g in run {
        p.extend(g.iter());
    }
    p
}

/// Every run of contour `groups` ([`split_groups`]) [`parts`] may try.
fn runs(groups: &[BezPath]) -> Vec<BezPath> {
    let mut out = vec![];
    for i in 0..groups.len() {
        for n in 1..=MAX_RUN.min(groups.len() - i) {
            if let Some(run) = groups.get(i..i + n) {
                out.push(joined(run));
            }
        }
    }
    out
}

/// The keys the index looks glyphs up by for the `shapes` (each with its contour groups) and
/// every run of their groups: their exact [`shape_key`](vectorcraft_text::retype::shape_key)s and,
/// with a `tolerance` above 0, at most [`MAX_NEAR_KEYS`](vectorcraft_text::retype::MAX_NEAR_KEYS)
/// distinct [`near_key`](vectorcraft_text::retype::near_key)s: every whole shape's first, in the
/// order the shapes come, then the runs of their groups. Paths past that many near keys are not
/// looked up for near matches.
fn lookup_keys<'a>(
    shapes: impl IntoIterator<Item = (&'a BezPath, &'a [BezPath])>,
    tolerance: f64,
) -> (std::collections::BTreeSet<u64>, Vec<vectorcraft_text::retype::NearKey>) {
    use vectorcraft_text::retype::{MAX_NEAR_KEYS, near_key, shape_key};
    let mut wanted = std::collections::BTreeSet::new();
    let mut near_wanted = vec![];
    let mut add = |run: &BezPath| {
        wanted.extend(shape_key(run));
        if tolerance > 0.0
            && near_wanted.len() < MAX_NEAR_KEYS
            && let Some(k) = near_key(run)
            && !near_wanted.contains(&k)
        {
            near_wanted.push(k);
        }
    };
    let shapes: Vec<(&BezPath, &[BezPath])> = shapes.into_iter().collect();
    // The whole shapes first, then the runs of their groups.
    for (path, _) in &shapes {
        add(path);
    }
    for (_, groups) in &shapes {
        for run in runs(groups) {
            add(&run);
        }
    }
    (wanted, near_wanted)
}

/// The outlines' near keys and the image letters' near keys ([`lookup_keys`], each in its own
/// order), at most [`MAX_NEAR_KEYS`](vectorcraft_text::retype::MAX_NEAR_KEYS) distinct ones in all.
/// When both have more than half that many, each keeps its first half; a side with fewer leaves
/// the rest of the room to the other, and room that keys both sides share leave free goes to the
/// outlines' next keys.
fn merged_near_keys(
    outline: Vec<vectorcraft_text::retype::NearKey>,
    image: Vec<vectorcraft_text::retype::NearKey>,
) -> Vec<vectorcraft_text::retype::NearKey> {
    use vectorcraft_text::retype::MAX_NEAR_KEYS;
    let half = MAX_NEAR_KEYS / 2;
    let outline_room = outline.len().min(half.max(MAX_NEAR_KEYS.saturating_sub(image.len())));
    let mut outline = outline.into_iter();
    let mut out: Vec<_> = outline.by_ref().take(outline_room).collect();
    for k in image.into_iter().take(MAX_NEAR_KEYS - outline_room).chain(outline) {
        if out.len() >= MAX_NEAR_KEYS {
            break;
        }
        if !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

/// The glyphs of `index` that `m`'s matches keep for a letter traced from an image (`path`), at
/// `tolerance`: those that paint the letter's ink, filled by the even-odd rule as traced, checked at
/// twice the letter's own leftover distance from the glyph rather than at the whole tolerance, so
/// the narrow counter of a bold e can be probed.
fn traced_painted(index: &RetypeIndex, ms: Vec<GlyphMatch>, path: &BezPath, tolerance: f64) -> Vec<GlyphMatch> {
    ms.iter().filter_map(|m| index.painted_agrees(m, path, false, (2.0 * m.residual).min(tolerance))).collect()
}

/// The candidates of a letter traced from an image (`path`) in `indexes`. A traced letter is
/// exactly a glyph only by chance, and a plain one (a bar) may be exactly one glyph and nearly
/// another: it takes the glyphs near matching finds within `tolerance` (exact ones only at 0), and
/// the glyphs around it decide. A glyph must paint its ink ([`traced_painted`]).
fn traced_candidates(indexes: &[&RetypeIndex], path: &BezPath, tolerance: f64) -> Vec<GlyphMatch> {
    indexes
        .iter()
        .flat_map(|ix| traced_painted(ix, if tolerance > 0.0 { ix.near_matches(path, tolerance) } else { ix.all_matches(path) }, path, tolerance))
        .collect()
}

/// The candidates of `path` in `indexes`: the exact ones of every index (for a `part` of a split
/// shape, either way round), or, when there are none and `near` is set, the near ones within
/// `tolerance`. With `fill` (`Some(nonzero)`, for a shape with a visible fill), only glyphs that
/// paint the area `path` paints under that rule are kept.
fn candidates(indexes: &[&RetypeIndex], path: &BezPath, part: bool, near: bool, fill: Option<bool>, tolerance: f64) -> Vec<GlyphMatch> {
    let painted = |index: &RetypeIndex, ms: Vec<GlyphMatch>, tol: f64| -> Vec<GlyphMatch> {
        match fill {
            Some(nonzero) => ms.iter().filter_map(|m| index.painted_agrees(m, path, nonzero, tol)).collect(),
            None => ms,
        }
    };
    let exact: Vec<GlyphMatch> =
        indexes.iter().flat_map(|ix| painted(ix, if part { ix.matches_either_way(path) } else { ix.all_matches(path) }, 0.0)).collect();
    if exact.is_empty() && near { indexes.iter().flat_map(|ix| painted(ix, ix.near_matches(path, tolerance), tolerance)).collect() } else { exact }
}

/// Joins whole shape `pc`, whose matches `ms` are near ones in faces other than `l`'s alone, to line
/// `l` by its near matches among the glyphs of `l`'s face in `indexes`: the 256 outlines closest to
/// a shape in proportion can all belong to other faces. Returns those matches when the shape
/// joins and `None` when the line stays unchanged. `tolerance` is the shape's own: for a letter
/// traced from an image, its glyphs must paint its ink as [`traced_painted`] checks. `truncated` is
/// set when no glyph found joins, the index with that face has no comparisons left for the glyphs it
/// holds in the shape's proportion, and the shape may lie on the line ([`may_reach`]).
fn join_in_line_face(
    l: &mut Line,
    pc: &Piece,
    ms: &[GlyphMatch],
    indexes: &[RetypeIndex],
    tolerance: f64,
    truncated: &mut bool,
) -> Option<Vec<GlyphMatch>> {
    let face = l.face.id();
    if !l.paints_like(pc) || ms.iter().any(|m| m.exact || m.face.id() == face) {
        return None;
    }
    let own = near_in_face(pc, indexes, tolerance, face);
    let joined = join(l, pc, &own);
    let cut_short = |ix: &RetypeIndex| is_spent(ix) && ix.has_near_candidates_in(&pc.path, face);
    *truncated |= !joined && tolerance > 0.0 && indexes.iter().any(cut_short) && may_reach(l, pc);
    joined.then_some(own)
}

/// Whether [`Line::may_reach`] shape `pc` holds for line `l`, or for a line of one shape in another
/// pose that [`join`] may turn it to.
fn may_reach(l: &Line, pc: &Piece) -> bool {
    let turned = |id: NodeId| alternative_poses(l).iter().any(|fp| reposed(l, id, fp).may_reach(pc));
    l.may_reach(pc) || matches!(l.pieces.as_slice(), [id] if turned(*id))
}

/// The near matches of whole shape `pc` among the glyphs of the face with id `face` in `indexes`
/// alone, within `tolerance` ([`RetypeIndex::near_matches_in`]), kept to those that paint what the
/// shape paints: a letter traced from an image as [`traced_painted`] checks, a shape with a visible
/// fill under its fill rule.
fn near_in_face(pc: &Piece, indexes: &[RetypeIndex], tolerance: f64, face: u32) -> Vec<GlyphMatch> {
    let fill = pc.filled.then_some(pc.nonzero);
    indexes
        .iter()
        .flat_map(|ix| {
            let found = ix.near_matches_in(&pc.path, tolerance, face);
            match fill {
                _ if pc.image.is_some() => traced_painted(ix, found, &pc.path, tolerance),
                Some(nonzero) => found.iter().filter_map(|m| ix.painted_agrees(m, &pc.path, nonzero, tolerance)).collect(),
                None => found,
            }
        })
        .collect()
}

/// The most faces [`shared_face_matches`] tries for one shape.
const MAX_SHARED_FACES: usize = 4;

/// A face's id, how many parts fit it, and the leftover distance of the closest glyph in it summed
/// over them.
type FaceVote = (u32, usize, f64);

/// The [`FaceVote`] of each face the parts in `found` fit, in the order the faces are first seen.
fn face_votes(found: &[Vec<Vec<GlyphMatch>>]) -> Vec<FaceVote> {
    let mut votes: Vec<FaceVote> = vec![];
    for ms in found.iter().flatten() {
        // Each part votes once for each face it fits, with the leftover distance of its
        // closest glyph in that face.
        let mut faces: Vec<(u32, f64)> = vec![];
        for m in ms {
            let residual = if m.residual.is_finite() { m.residual } else { f64::INFINITY };
            match faces.iter_mut().find(|(f, _)| *f == m.face.id()) {
                Some(f) => f.1 = f.1.min(residual),
                None => faces.push((m.face.id(), residual)),
            }
        }
        for (f, residual) in faces {
            match votes.iter_mut().find(|(v, ..)| *v == f) {
                Some(v) => {
                    v.1 += 1;
                    v.2 += residual;
                }
                None => votes.push((f, 1, residual)),
            }
        }
    }
    votes
}

/// Shapes eligible for the shared-face retry, in piece order, and the near keys to index.
/// Once the key limit is reached, only shapes with a key already admitted can still be retried.
fn shared_face_misses(pieces: &[Piece], found: &[Vec<Vec<GlyphMatch>>], tolerance: f64, image_tolerance: f64) -> (Vec<(usize, f64)>, Vec<NearKey>) {
    let mut misses = vec![];
    let mut near = vec![];
    for (i, (pc, parts)) in pieces.iter().zip(found.iter()).enumerate() {
        let tol = if pc.image.is_some() { image_tolerance } else { tolerance };
        if pc.keeps_outline || !parts.is_empty() || tol <= 0.0 {
            continue;
        }
        let Some(key) = near_key(&pc.path) else { continue };
        if !near.contains(&key) {
            if near.len() >= MAX_NEAR_KEYS {
                continue;
            }
            near.push(key);
        }
        misses.push((i, tol));
    }
    (misses, near)
}

/// The shapes that gain matches with [`shared_face_matches`].
#[cfg(test)]
fn matched_in_shared_faces(
    pieces: &[Piece],
    found: &mut [Vec<Vec<GlyphMatch>>],
    build: impl Fn(Vec<Arc<vectorcraft_text::FontFace>>, &[NearKey]) -> RetypeIndex,
    tolerance: f64,
    image_tolerance: f64,
) -> std::collections::HashSet<usize> {
    shared_face_matches(pieces, found, build, tolerance, image_tolerance).0
}

/// Matches whole shapes with no parts in `found`, a positive tolerance, and a near key. `build`
/// indexes only the near keys of these shapes and up to [`MAX_SHARED_FACES`] faces, ranked by
/// votes and then by the least summed distance ([`face_votes`]). The outlines and the letters traced
/// from images share its comparisons ([`in_shares`]). Retries update matches with [`apply_retry`].
/// Returns the indices of the shapes that gain matches, and the remaining comparisons when it
/// builds an index.
fn shared_face_matches(
    pieces: &[Piece],
    found: &mut [Vec<Vec<GlyphMatch>>],
    build: impl Fn(Vec<Arc<vectorcraft_text::FontFace>>, &[NearKey]) -> RetypeIndex,
    tolerance: f64,
    image_tolerance: f64,
) -> (std::collections::HashSet<usize>, Option<u64>) {
    let mut rescued = std::collections::HashSet::new();
    let (misses, near) = shared_face_misses(pieces, found, tolerance, image_tolerance);
    if misses.is_empty() {
        return (rescued, None);
    }
    let mut votes = face_votes(found);
    votes.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.total_cmp(&b.2)));
    let faces: Vec<Arc<vectorcraft_text::FontFace>> = votes
        .iter()
        .take(MAX_SHARED_FACES)
        .filter_map(|(id, ..)| found.iter().flatten().flatten().find(|m| m.face.id() == *id).map(|m| m.face.clone()))
        .collect();
    if faces.is_empty() {
        return (rescued, None);
    }
    let ids: Vec<u32> = faces.iter().map(|f| f.id()).collect();
    let index = build(faces, &near);
    let traced = |k: &usize| misses.get(*k).and_then(|(i, _)| pieces.get(*i)).is_some_and(|pc| pc.image.is_some());
    let (letters, outlines): (Vec<usize>, Vec<usize>) = (0..misses.len()).partition(traced);
    in_shares(&outlines, &letters, false, &[&index], &mut |k, retry| {
        let Some(&(i, tol)) = misses.get(k) else { return };
        let (Some(pc), Some(parts)) = (pieces.get(i), found.get_mut(i)) else { return };
        let ms: Vec<GlyphMatch> = ids.iter().flat_map(|face| near_in_face(pc, std::slice::from_ref(&index), tol, *face)).collect();
        if !ms.is_empty() && apply_retry(parts, vec![ms], retry && is_spent(&index)) {
            rescued.insert(i);
        }
    });
    (rescued, Some(index.near_work_left()))
}

#[cfg(not(test))]
fn near_work() -> u64 {
    vectorcraft_text::retype::NEAR_WORK
}

#[cfg(test)]
thread_local! {
    /// The comparisons near matching may make in one index of a command
    /// ([`NEAR_WORK`](vectorcraft_text::retype::NEAR_WORK)), lowered by tests on their own thread.
    static NEAR_LIMIT: std::cell::Cell<u64> = const { std::cell::Cell::new(vectorcraft_text::retype::NEAR_WORK) };
}

#[cfg(test)]
fn near_work() -> u64 {
    NEAR_LIMIT.with(|c| c.get())
}

/// Does `index` hold glyphs and have no comparison left to match them nearly?
fn is_spent(index: &RetypeIndex) -> bool {
    !index.is_empty() && index.near_work_is_spent()
}

/// Takes a nonempty retry when the old result is empty or every index still has comparisons.
/// With a spent index and a nonempty result, adds missing candidates only when both results split
/// the outline at the same contour boundaries, then orders them with [`sort_near`].
/// Returns whether it replaces the result or adds a candidate.
fn apply_retry(parts: &mut Vec<Vec<GlyphMatch>>, matched: Vec<Vec<GlyphMatch>>, spent: bool) -> bool {
    if matched.is_empty() {
        return false;
    }
    if parts.is_empty() || !spent {
        *parts = matched;
        return true;
    }
    // Parts are contiguous runs in order, so matching contour counts give the same boundaries.
    if parts.len() != matched.len()
        || !parts.iter().zip(&matched).all(|(old, new)| old.first().zip(new.first()).is_some_and(|(a, b)| a.contours == b.contours))
    {
        return false;
    }
    let mut changed = false;
    for (old, new) in parts.iter_mut().zip(matched) {
        let before = old.len();
        for m in new {
            if !old.iter().any(|k| k.face.id() == m.face.id() && k.ch == m.ch && k.scale == m.scale && k.angle == m.angle && k.origin == m.origin) {
                old.push(m);
            }
        }
        if old.len() > before {
            sort_near(old);
            changed = true;
        }
    }
    changed
}

/// Puts the exact fits of `ms` first, and both kinds in the order [`RetypeIndex::near_matches`] gives:
/// the upright glyphs first, then the closest, then by face, here in the order the faces come in `ms`,
/// and by character.
fn sort_near(ms: &mut [GlyphMatch]) {
    let mut places: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
    for m in ms.iter() {
        let next = places.len();
        places.entry(m.face.id()).or_insert(next);
    }
    let place = |m: &GlyphMatch| places.get(&m.face.id()).copied();
    ms.sort_by(|a, b| {
        let kind = b.exact.cmp(&a.exact).then(a.is_turned().cmp(&b.is_turned()));
        kind.then(a.residual.total_cmp(&b.residual)).then(place(a).cmp(&place(b))).then(a.ch.cmp(&b.ch))
    });
}

/// Where near matching ran out of comparisons.
#[derive(Debug, Default, PartialEq)]
struct RanOut {
    /// For some shape that is not compared again.
    limited: bool,
    /// The outlines, by number, to compare again once the letters in the images' other ink are read.
    cut: Vec<usize>,
}

/// Calls `each` with the number of every shape of `outlines` and of `letters` (those traced from
/// images), so that the outlines and the images each have a share of the comparisons `indexes` have
/// left. The outlines come first, with half of them. The letters take the other half and what the
/// outlines leave. With the remaining comparisons, `each` retries the outlines starting at the
/// first outline that leaves any index holding glyphs out of comparisons on the first pass. The
/// second argument to `each` is true for those retries. With `kept`, the remaining comparisons
/// go to the letters in the images' other ink first, and the outlines to retry are returned
/// instead ([`retry_cut`]).
fn in_shares(outlines: &[usize], letters: &[usize], kept: bool, indexes: &[&RetypeIndex], each: &mut dyn FnMut(usize, bool)) -> RanOut {
    // Returns the shapes starting where an index first runs out of comparisons.
    fn cut<'a>(shapes: &'a [usize], indexes: &[&RetypeIndex], retry: bool, each: &mut dyn FnMut(usize, bool)) -> &'a [usize] {
        let mut left: &[usize] = &[];
        for (at, i) in shapes.iter().enumerate() {
            each(*i, retry);
            if left.is_empty() && indexes.iter().any(|ix| is_spent(ix)) {
                left = shapes.get(at..).unwrap_or_default();
            }
        }
        left
    }
    let shared = kept || !letters.is_empty();
    let held: Vec<u64> = indexes.iter().map(|ix| if shared { ix.take_near_work(ix.near_work_left() / 2) } else { 0 }).collect();
    let mut left = cut(outlines, indexes, false, each);
    for (ix, work) in indexes.iter().zip(held) {
        ix.give_back_near_work(work);
    }
    let limited = !cut(letters, indexes, false, each).is_empty();
    if kept {
        return RanOut { limited, cut: left.to_vec() };
    }
    if shared {
        left = cut(left, indexes, true, each);
    }
    RanOut { limited: limited || !left.is_empty(), cut: vec![] }
}

/// The parts of the shape `path` ([`parts`]: the whole shape, or the glyphs of its contour
/// `groups`), each with its [`candidates`] in `indexes`; empty when it matches nothing. `fill` is
/// as [`candidates`] takes it, and `once` is set when the shape paints its overlaps once, as
/// several objects would ([`paints_once`]).
fn shape_parts(path: &BezPath, groups: &[BezPath], fill: Option<bool>, once: bool, indexes: &[&RetypeIndex], tolerance: f64) -> Vec<Vec<GlyphMatch>> {
    let find = |p: &BezPath, part: bool, near: bool| candidates(indexes, p, part, near, fill, tolerance);
    // Parts that all match exactly are checked at tolerance 0, in the near phase as in the exact
    // one; only a part that matches nearly brings the tolerance in. The glyphs of a split may
    // become separate objects: when the shape does not paint its overlaps as several objects
    // would (translucent, another blend, a gradient or pattern fill, a stroke), its parts must not
    // overlap, which the parts read by the even-odd rule against them all joined show.
    let together = |runs: &[BezPath], near: bool| {
        if fill.is_none() && once {
            return true;
        }
        let nearly = near && runs.iter().any(|r| find(r, true, false).is_empty());
        let tol = if nearly { tolerance } else { 0.0 };
        fill.is_none_or(|nz| vectorcraft_text::retype::parts_paint_alike(path, runs, nz, tol))
            && (once || vectorcraft_text::retype::parts_paint_alike(&joined(runs), runs, false, tol))
    };
    parts(path, groups, &find, &together)
}

/// [`shape_parts`] of the outline `pc` with the contour `groups`.
fn outline_parts(pc: &Piece, groups: &[BezPath], indexes: &[&RetypeIndex], tolerance: f64) -> Vec<Vec<GlyphMatch>> {
    let once = paints_once(pc.opacity, pc.blend, &pc.appearance);
    shape_parts(&pc.path, groups, pc.filled.then_some(pc.nonzero), once, indexes, tolerance)
}

/// Each of `pieces`' parts, as [`shape_parts`] finds them in `indexes` at `tolerance`: none for a
/// piece that keeps its outline or matches nothing. `groups` holds each piece's contour groups. A
/// letter traced from an image is one letter already, matched whole at `image_tolerance`
/// ([`traced_candidates`]), in `image_indexes` when given: its parts (an i's stem and dot) may each
/// be another glyph exactly. The outlines and those letters share the comparisons of `indexes` as
/// [`in_shares`] says, which takes `kept`. Retries update matches with [`apply_retry`]. With the
/// parts, where the comparisons ran out.
fn match_pieces(
    pieces: &[Piece],
    groups: &[Vec<BezPath>],
    indexes: &[&RetypeIndex],
    tolerance: f64,
    image_tolerance: f64,
    image_indexes: Option<&[&RetypeIndex]>,
    kept: bool,
) -> (Vec<Vec<Vec<GlyphMatch>>>, RanOut) {
    let numbers = |traced: bool| -> Vec<usize> {
        pieces.iter().enumerate().filter(|(_, pc)| !pc.keeps_outline && pc.image.is_some() == traced).map(|(i, _)| i).collect()
    };
    let mut found: Vec<Vec<Vec<GlyphMatch>>> = vec![vec![]; pieces.len()];
    let mut ran_out = in_shares(&numbers(false), &numbers(true), kept, indexes, &mut |i, retry| {
        let (Some(pc), Some(parts)) = (pieces.get(i), found.get_mut(i)) else { return };
        if pc.image.is_some() {
            let ms = traced_candidates(image_indexes.unwrap_or(indexes), &pc.path, image_tolerance);
            if !ms.is_empty() {
                parts.push(ms);
            }
            return;
        }
        let matched = outline_parts(pc, groups.get(i).map(Vec::as_slice).unwrap_or_default(), indexes, tolerance);
        if retry {
            apply_retry(parts, matched, indexes.iter().any(|ix| is_spent(ix)));
        } else {
            *parts = matched;
        }
    });
    // The indexes the letters have for themselves have comparisons of their own.
    let mut own = image_indexes.unwrap_or_default().iter().filter(|ix| !indexes.iter().any(|k| std::ptr::eq(*k, **ix)));
    ran_out.limited |= own.any(|ix| is_spent(ix));
    (found, ran_out)
}

/// The numbers of outlines and the parts found for each.
type MatchedAgain = Vec<(usize, Vec<Vec<GlyphMatch>>)>;

/// Compares the outlines `cut`, numbers in `pieces`, that `found` holds no part for again, with the
/// comparisons `index` has left, adds their parts to `found` and returns them too. The search of
/// other fonts then looks only for the outlines that no glyph of `index` matches. The comparisons go
/// back to `index`, for the letters in the images' other ink and [`retry_cut`]. A cancel stops it
/// between the outlines.
fn match_cut_again(
    pieces: &[Piece],
    groups: &[Vec<BezPath>],
    found: &mut [Vec<Vec<GlyphMatch>>],
    cut: &[usize],
    index: &RetypeIndex,
    tolerance: f64,
) -> Result<MatchedAgain> {
    let before = index.near_work_left();
    let mut matched = vec![];
    for &i in cut {
        vectorcraft_doc::cancel::check()?;
        if index.near_work_is_spent() {
            break;
        }
        let (Some(pc), Some(groups), Some(parts)) = (pieces.get(i), groups.get(i), found.get_mut(i)) else { continue };
        if parts.is_empty() {
            *parts = outline_parts(pc, groups, &[index], tolerance);
            if !parts.is_empty() {
                matched.push((i, parts.clone()));
            }
        }
    }
    index.give_back_near_work(before.saturating_sub(index.near_work_left()));
    Ok(matched)
}

/// Keeps the candidates from [`match_cut_again`] when a later pass finds nothing or splits the outline into parts at the
/// same contours.
fn keep_matched_again(found: &mut [Vec<Vec<GlyphMatch>>], matched: MatchedAgain) {
    for (i, earlier) in matched {
        if let Some(parts) = found.get_mut(i) {
            apply_retry(parts, earlier, true);
        }
    }
}

/// The outlines [`retry_cut`] compares again, each a number in `pieces` and its contour groups. `cut`
/// gives the place in `groups` of each outline cut short, by id. One read as `united` letters stays as
/// it is read.
fn still_cut<'a>(
    pieces: &[Piece],
    groups: &'a [Vec<BezPath>],
    cut: &std::collections::HashMap<NodeId, usize>,
    united: &std::collections::HashSet<usize>,
) -> Vec<(usize, &'a [BezPath])> {
    let numbered = pieces.iter().enumerate().filter(|(i, _)| !united.contains(i));
    numbered.filter_map(|(i, pc)| Some((i, groups.get(*cut.get(&pc.id)?)?.as_slice()))).collect()
}

/// Compares the outlines `cut` (each a number in `pieces` and its contour groups) again in `indexes`,
/// once the letters in the images' `other` ink are read. The comparisons those letters took come out
/// of the first index. What is left after the outlines is shared out with the indexes of `other`,
/// for the lookups in the face of a line, also when `cut` is empty. Updates `found` with
/// [`apply_retry`]; an outline whose matches are replaced is no longer one of `rescued`. Returns the
/// votes of every shape ([`face_votes`]) when an outline gains matches, and whether the comparisons
/// ran out for some outline. A cancel stops it before the first outline.
fn retry_cut(
    pieces: &[Piece],
    cut: &[(usize, &[BezPath])],
    found: &mut [Vec<Vec<GlyphMatch>>],
    rescued: &mut std::collections::HashSet<usize>,
    indexes: &[RetypeIndex],
    other: &inks::OtherInk,
    tolerance: f64,
) -> Result<(Option<Vec<FaceVote>>, bool)> {
    vectorcraft_doc::cancel::check()?;
    let every: Vec<&RetypeIndex> = indexes.iter().collect();
    if let Some(first) = indexes.first() {
        first.take_near_work(other.used);
    }
    let numbers: Vec<usize> = (0..cut.len()).collect();
    let mut gained = false;
    let ran_out = in_shares(&numbers, &[], false, &every, &mut |k, _| {
        if every.iter().all(|ix| ix.is_empty() || ix.near_work_is_spent()) {
            return;
        }
        let Some(&(i, groups)) = cut.get(k) else { return };
        let (Some(pc), Some(parts)) = (pieces.get(i), found.get_mut(i)) else { return };
        let matched = outline_parts(pc, groups, &every, tolerance);
        let spent = every.iter().any(|ix| is_spent(ix));
        if apply_retry(parts, matched, spent) {
            gained = true;
            if !spent {
                rescued.remove(&i);
            }
        }
    });
    if let Some(first) = indexes.first() {
        let share = first.near_work_left() / (other.indexes.len() as u64 + 1);
        for ix in &other.indexes {
            ix.take_near_work(ix.near_work_left().saturating_sub(share));
            first.take_near_work(ix.near_work_left());
        }
    }
    Ok((gained.then(|| face_votes(found)), ran_out.limited))
}

/// Is a shape of `pieces` that near matching compares, at `tolerance` or for a letter traced from an
/// image at `image_tolerance`, with no match in `found` and no entry in `hidden`?
fn is_left(
    pieces: &[Piece],
    found: &[Vec<Vec<GlyphMatch>>],
    hidden: &std::collections::HashSet<usize>,
    tolerance: f64,
    image_tolerance: f64,
) -> bool {
    let compared = |pc: &Piece| !pc.keeps_outline && if pc.image.is_some() { image_tolerance > 0.0 } else { tolerance > 0.0 };
    pieces.iter().zip(found).enumerate().any(|(i, (pc, parts))| parts.is_empty() && !hidden.contains(&i) && compared(pc))
}

/// Add the search's fitted glyphs to their traced letters.
fn add_verified_letters(letters: &mut [(&BezPath, Vec<GlyphMatch>)], installed: &installed::Installed, tolerance: f64) {
    if installed.letter_tolerance != tolerance {
        return;
    }
    for matches in &installed.letter_matches {
        for (slot, glyph) in &matches.glyphs {
            let Some((_, candidates)) = letters.get_mut(*slot) else { continue };
            if !candidates.iter().any(|m| m.face.id() == glyph.face.id() && m.gid == glyph.gid) {
                candidates.push(glyph.clone());
            }
        }
    }
}

/// The closest glyph that can start a line.
fn closest_character(glyphs: &[GlyphMatch]) -> Option<&GlyphMatch> {
    glyphs.iter().filter(|m| starts_line(m)).min_by(|a, b| a.residual.total_cmp(&b.residual))
}

/// Keep at most eight distinct glyphs per face and letter in match order, including the closest character.
fn keep_letter_fits(glyphs: &mut Vec<GlyphMatch>) {
    glyphs.sort_by_key(|m| m.face.id());
    let mut closest =
        glyphs.chunk_by(|a, b| a.face.id() == b.face.id()).map(|matches| closest_character(matches).map(|m| m.gid)).collect::<Vec<_>>().into_iter();
    let mut face = None;
    let mut reserved = None;
    let mut gids = Vec::with_capacity(8);
    glyphs.retain(|glyph| {
        if face != Some(glyph.face.id()) {
            face = Some(glyph.face.id());
            reserved = closest.next().flatten();
            gids.clear();
        }
        let closest = reserved == Some(glyph.gid);
        if gids.len() == 8 || (gids.len() == 7 && reserved.is_some() && !closest) || gids.contains(&glyph.gid) {
            return false;
        }
        if closest {
            reserved = None;
        }
        gids.push(glyph.gid);
        true
    });
}

/// Shared point comparisons for fitting letters to faces confirmed by the letter search.
const LETTER_REFIT_WORK: u64 = 2_000_000_000;

/// Fit unchecked pairs and update the count of incomplete faces. With each face comes whether it stays
/// counted however its letters fit ([`installed::Installed::outsides_left`]).
/// Each fit considers at most 24 outlines, fewer for letters with multiple contours. Selection
/// and search limits bound the number of letters and faces, and each index bounds glyph sampling.
fn refit_installed_letters<'a>(
    db: &FontDb,
    faces: impl Iterator<Item = (&'a Arc<vectorcraft_text::FontFace>, &'a installed::LetterMatches, bool)>,
    letters: &mut [(&BezPath, Vec<GlyphMatch>)],
    tolerance: f64,
    script: Option<Script>,
    mut work: u64,
    skipped: &mut usize,
) -> Result<()> {
    if letters.is_empty() || tolerance <= 0.0 {
        return Ok(());
    }
    let (keys, near) = lookup_keys(letters.iter().map(|(path, _)| (*path, &[][..])), tolerance);
    for (face, sample, stays_counted) in faces {
        vectorcraft_doc::cancel::check()?;
        let mut index = None;
        let mut incomplete = false;
        for (slot, (path, candidates)) in letters.iter_mut().enumerate() {
            if sample.checked.contains(&slot) {
                continue;
            }
            let Some(key) = near_key(path) else { continue };
            // Start a fit only when the shared allowance can fund its full per-shape budget.
            if work < NEAR_SHAPE_WORK {
                incomplete = true;
                break;
            }
            vectorcraft_doc::cancel::check()?;
            let index = index.get_or_insert_with(|| RetypeIndex::build_near_in(db, [face.clone()], &keys, &near, script));
            let (fits, complete) = index.near_matches_closest(path, tolerance, installed::outline_limit(key), &mut work);
            candidates.extend(traced_painted(index, fits, path, tolerance));
            incomplete |= !complete;
        }
        if !stays_counted {
            *skipped = *skipped - usize::from(sample.incomplete) + usize::from(incomplete);
        }
    }
    Ok(())
}

/// Fit installed faces to the trace within the matching limits.
/// Faces found only through outlines share a normal matcher.
fn complete_installed_letters(
    db: &FontDb,
    paths: &[&BezPath],
    installed: &mut installed::Installed,
    tolerance: f64,
    script: Option<Script>,
    beside: &[&RetypeIndex],
    work: u64,
) -> Result<()> {
    if paths.is_empty() || installed.faces.is_empty() || (installed.letters_complete && installed.letter_tolerance == tolerance) {
        return Ok(());
    }
    vectorcraft_doc::cancel::check()?;
    let faces: Vec<_> = installed.faces.iter().filter(|f| !beside.iter().any(|ix| ix.faces().iter().any(|loaded| loaded.id() == f.id()))).collect();
    let sample = |face| installed.letter_matches.iter().find(|entry| installed.letter_tolerance == tolerance && entry.face == face);
    let mut letters: Vec<_> = paths.iter().map(|&path| (path, Vec::new())).collect();
    add_verified_letters(&mut letters, installed, tolerance);
    let confirmed = faces.iter().filter_map(|&f| sample(f.id()).map(|entry| (f, entry, installed.outsides_left.contains(&f.id()))));
    let mut skipped = installed.skipped;
    refit_installed_letters(db, confirmed, &mut letters, tolerance, script, work, &mut skipped)?;
    let outline_faces: Vec<_> = faces.iter().copied().filter(|f| sample(f.id()).is_none()).cloned().collect();
    let index = (!outline_faces.is_empty()).then(|| {
        let (keys, near) = lookup_keys(paths.iter().map(|&path| (path, &[][..])), tolerance);
        RetypeIndex::build_near_in(db, outline_faces, &keys, &near, script).with_near_work(near_work())
    });
    let mut entries: Vec<_> =
        faces.iter().map(|f| installed::LetterMatches { face: f.id(), checked: vec![], incomplete: false, glyphs: vec![] }).collect();
    let slots: std::collections::HashMap<_, _> = entries.iter().enumerate().map(|(i, entry)| (entry.face, i)).collect();
    for (slot, (path, mut candidates)) in letters.into_iter().enumerate() {
        vectorcraft_doc::cancel::check()?;
        if let Some(index) = &index {
            candidates.extend(traced_candidates(&[index], path, tolerance));
        }
        keep_letter_fits(&mut candidates);
        for glyph in candidates {
            let Some(entry) = slots.get(&glyph.face.id()).and_then(|&i| entries.get_mut(i)) else { continue };
            entry.glyphs.push((slot, glyph));
        }
    }
    installed.skipped = skipped;
    installed.spent |= index.as_ref().is_some_and(is_spent);
    installed.letter_matches = entries;
    installed.letter_tolerance = tolerance;
    installed.letters_complete = true;
    Ok(())
}

/// Give each traced letter the installed glyphs fitted to that slot.
fn match_installed_letters(pieces: &[Piece], found: &mut [Vec<Vec<GlyphMatch>>], installed: &installed::Installed, tolerance: f64) {
    if installed.letter_matches.is_empty() {
        return;
    }
    let mut letters: Vec<_> = pieces.iter().filter(|pc| pc.image.is_some()).map(|pc| (&pc.path, Vec::new())).collect();
    let parts = found.iter_mut().zip(pieces).filter(|(_, pc)| pc.image.is_some());
    for ((parts, _), (_, matches)) in parts.zip(&mut letters) {
        *matches = parts.pop().unwrap_or_default();
    }
    add_verified_letters(&mut letters, installed, tolerance);
    for ((parts, pc), (_, matches)) in found.iter_mut().zip(pieces).filter(|(_, pc)| pc.image.is_some()).zip(letters) {
        if !pc.keeps_outline && !matches.is_empty() {
            parts.push(matches);
        }
    }
}

/// Whether a selected image can be read without exposing hidden or clipped text.
fn image_readable(d: &Document, n: &Node) -> bool {
    d.is_editable(n.id)
        && !n.is_distorted_image()
        && d.ancestry(n.id).is_some_and(|ids| {
            ids.iter().all(|id| {
                d.node(*id).is_some_and(|a| {
                    a.extras().mask.is_none()
                        && a.appearance.is_basic()
                        && !matches!(a.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. })
                })
            })
        })
}

/// Whether the convex `quad`, its corners in order, and `area` share more than an edge: no side of either has them on
/// its two sides.
fn quad_overlaps(quad: &[Point; 4], area: Rect) -> bool {
    let corners = [Point::new(area.x0, area.y0), Point::new(area.x1, area.y0), Point::new(area.x1, area.y1), Point::new(area.x0, area.y1)];
    let range = |points: &[Point; 4], axis: Vec2| {
        let along = points.iter().map(|p| p.to_vec2().dot(axis));
        along.fold((f64::INFINITY, f64::NEG_INFINITY), |(least, most), at| (least.min(at), most.max(at)))
    };
    let apart = |axis: Vec2| {
        let ((from, to), (area_from, area_to)) = (range(quad, axis), range(&corners, axis));
        to <= area_from || area_to <= from
    };
    let sides = quad.iter().zip(quad.iter().cycle().skip(1)).map(|(a, b)| *b - *a).filter(|side| side.hypot2() > 0.0);
    let mut axes = sides.map(|side| Vec2::new(-side.y, side.x)).chain([Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0)]);
    !axes.any(apart)
}

/// The selected placed images among `roots` that are not read ([`image_readable`]), in their order: with an `area`,
/// those that reach into it.
fn images_not_read(d: &Document, roots: &[NodeId], area: Option<Rect>) -> Vec<NodeId> {
    let reaches = |n: &Node| area.is_none_or(|area| n.image_corners().is_some_and(|quad| quad_overlaps(&quad, area)));
    let not_read = |n: &Node| matches!(n.kind, NodeKind::Image(_)) && !image_readable(d, n) && reaches(n);
    roots.iter().copied().filter(|id| d.node(*id).is_some_and(not_read)).collect()
}

/// The shapes `type.retype` compares for the selected `roots` of `d`, in paint order: the outlined
/// shapes, and the letters traced at `threshold` from the selected placed images (with `None`, the
/// images that are read are not traced and give no shape), those of each image followed by its letters
/// in the other ink ([`inks`]); whether shapes past the limits were
/// left out, the letters in the other ink first; and the selected images that are not read. An error
/// when the selection holds no shape and no image that is read.
fn retype_pieces(d: &Document, roots: &[NodeId], threshold: Option<u8>) -> Result<(Vec<Piece>, bool, Vec<NodeId>)> {
    retype_pieces_in(d, roots, threshold, None)
}

/// [`retype_pieces`], with an `area` only the shapes whose middle lies in it: an image's letters are
/// then traced from the pixels in the area, at a threshold of their own
/// ([`image::letters_in_area`]), and an area without a shape is no error. The shapes that lie across
/// the edge of the area ([`lies_across`]) come after all of those, while there is room, as they may be
/// touching or united letters with one centered in the area: [`fonts::rank_pieces`] reads them.
fn retype_pieces_in(d: &Document, roots: &[NodeId], threshold: Option<u8>, area: Option<Rect>) -> Result<(Vec<Piece>, bool, Vec<NodeId>)> {
    let mut pieces = vec![];
    let mut across = vec![];
    let mut others = vec![];
    // For each image traced, where its letters in the other ink go in `pieces`, and how many they are.
    let mut places = vec![];
    let mut truncated = false;
    let mut last: Option<(Option<NodeId>, usize)> = None;
    // Carried across roots: a selected root that yields no shape (live type, an open path) still
    // ends the line.
    let mut barrier = true;
    // Selected images traced, the selected images that are not read, and the id the next letter
    // traced from one takes.
    let mut images = 0usize;
    let not_read = images_not_read(d, roots, area);
    // Letters are no objects: their ids start past every object's.
    let mut next_letter = d.peek_next_id();
    for r in roots {
        let Some(n) = d.node(*r) else { continue };
        let parent = d.parent_of(*r);
        let idx = d.position(*r).map(|(_, i, _)| i);
        // A root right after the last one, in the same parent, continues its lines; unselected art
        // between two roots is a barrier.
        if !matches!((last, idx), (Some((p, i)), Some(j)) if p == parent && i + 1 == j) {
            barrier = true;
        }
        last = idx.map(|i| (parent, i));
        // A selected placed image: the letters traced from it, while the image stays. The image
        // and its ancestors must be editable and free of clipping, opacity masks and effects;
        // a distorted image cannot place its type over the displayed lettering either.
        if let NodeKind::Image(img) = &n.kind {
            if image_readable(d, n) {
                images += 1;
                match (threshold, MAX_PIECES.saturating_sub(pieces.len())) {
                    (None, _) => {}
                    // No letter would be taken: the image is not traced.
                    (Some(threshold), 0) => {
                        if area.is_none_or(|area| image::lies_in(d, n, img, area)) {
                            image::validate(d, n, img)?;
                            truncated |= threshold != 0;
                        }
                    }
                    (Some(threshold), room) => {
                        let (first, other) = match area {
                            Some(area) => {
                                let read = image::letters_in_area(d, n, img, area, room, &mut next_letter, &mut truncated)?;
                                across.extend(read.across);
                                truncated |= across.len() > MAX_PIECES;
                                across.truncate(MAX_PIECES);
                                (read.first, read.other)
                            }
                            None => image::letters(d, n, img, threshold, (room, others.len()), &mut next_letter, &mut truncated)?,
                        };
                        pieces.extend(first);
                        let (other, removed) = inks::with_room(other, pieces.len(), &mut others, &mut places, area);
                        truncated |= removed;
                        // One past the limit tells that it left some out.
                        let before = others.len();
                        others.extend(other.into_iter().take((MAX_PIECES + 1).saturating_sub(before)));
                        places.push((pieces.len(), others.len() - before));
                    }
                }
            }
            barrier = true;
            continue;
        }
        collect_in(n, parent, 0, area.map_or(Keep::All, Keep::In), &mut barrier, &mut truncated, &mut pieces);
        if let Some(area) = area {
            let mut cut = false;
            collect_in(n, parent, 0, Keep::Across(area), &mut true, &mut cut, &mut across);
            truncated |= cut;
        }
    }
    if pieces.is_empty() && images == 0 && area.is_none() {
        return Err(EngineError::Other(if not_read.is_empty() {
            "Retype: select outlined text (paths or compound paths)".into()
        } else {
            "Retype: images that are locked, hidden, distorted, clipped, or have an opacity mask or effects are not read".into()
        }));
    }
    // Outlines collected after the images take slots too.
    let (_, removed) = inks::with_room(vec![], pieces.len(), &mut others, &mut places, area);
    truncated |= removed;
    truncated |= inks::add(&mut pieces, others, &places, next_letter);
    let room = MAX_PIECES.saturating_sub(pieces.len());
    truncated |= across.len() > room;
    pieces.extend(across.into_iter().take(room));
    Ok((pieces, truncated, not_read))
}

/// What the limits left out, for the error when no shape converts: shapes or image parts when
/// `truncated`, and the count of installed fonts `skipped`.
fn limits_reached(truncated: bool, skipped: usize) -> String {
    let mut text = String::new();
    if truncated {
        text.push_str("; processing limit reached, some shapes or image parts were omitted");
    }
    if skipped > 0 {
        text.push_str(&format!("; installed fonts not fully compared: {skipped}"));
    }
    text
}

#[cfg(test)]
thread_local! {
    /// Called on this thread each time letters that touch, are united or are in an image's other ink are read.
    static ON_READ: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

/// Calls [`ON_READ`]'s hook.
#[cfg(test)]
fn reading_starts() {
    ON_READ.with(|hook| {
        if let Some(hook) = hook.borrow().as_ref() {
            hook();
        }
    });
}

/// The params `type.retype` matches the selected shapes by.
#[derive(Clone, Debug, PartialEq)]
struct Asked {
    fonts: Vec<String>,
    tolerance: Option<f64>,
    threshold: u8,
}

impl Asked {
    fn new(p: &Value) -> Result<Self> {
        let fonts = fonts_param(p)?;
        let tolerance = p.get("tolerance").map(|_| tolerance_param(p)).transpose()?;
        Ok(Asked { fonts, tolerance, threshold: image::threshold_param("type.retype", p)? })
    }

    /// The tolerances for outlines, for letters traced from an image and for outlined letters united
    /// into one contour. Outlines keep the exact default when an image is selected with them.
    fn tolerances(&self) -> (f64, f64, f64) {
        let or = |default: f64| self.tolerance.unwrap_or(default);
        (or(0.0), or(image::DEFAULT_TOLERANCE), or(united::TOLERANCE))
    }
}

/// What the glyphs to compare shapes with are looked up by.
struct Lookup {
    /// Each shape's contour groups ([`split_groups`]), none for a letter traced from an image.
    groups: Vec<Vec<BezPath>>,
    /// The keys of exact matches.
    wanted: std::collections::BTreeSet<u64>,
    /// Those of the letters traced from images alone.
    image_wanted: std::collections::BTreeSet<u64>,
    /// The keys of near matches.
    near: Vec<NearKey>,
}

impl Lookup {
    /// The lookup of `pieces`, the outlines at `tolerance` and the letters traced from images at
    /// `image_tolerance`.
    fn new(pieces: &[Piece], tolerance: f64, image_tolerance: f64) -> Self {
        // Only glyphs with a selected shape's key (segments per contour) can match one exactly, and
        // only glyphs with as many contours and a close area-to-length ratio nearly: the others are
        // not sampled. A shape of several glyphs is looked up by the runs of its groups too. A
        // letter traced from an image is one letter already, matched whole, at its own tolerance.
        let mut budget = MAX_SPLIT_TOTAL_CONTOURS;
        let groups: Vec<Vec<BezPath>> =
            pieces.iter().map(|pc| if pc.keeps_outline || pc.image.is_some() { vec![] } else { split_groups(&pc.path, &mut budget) }).collect();
        let keys_of = |from_image: bool, tolerance: f64| {
            lookup_keys(
                pieces
                    .iter()
                    .zip(&groups)
                    .filter(|(pc, _)| !pc.keeps_outline && pc.image.is_some() == from_image)
                    .map(|(pc, g)| (&pc.path, g.as_slice())),
                tolerance,
            )
        };
        let (mut wanted, outline_near) = keys_of(false, tolerance);
        let (image_wanted, image_near) = keys_of(true, image_tolerance);
        wanted.extend(image_wanted.iter().copied());
        Lookup { groups, wanted, image_wanted, near: merged_near_keys(outline_near, image_near) }
    }
}

/// The selected shapes and the glyphs they match, before lines are made of them.
struct Matched {
    /// The shapes, with the letters read from the images after the others.
    pieces: Vec<Piece>,
    /// Each shape's parts (one, unless it holds several glyphs), each with its candidates.
    found: Vec<Vec<Vec<GlyphMatch>>>,
    /// How many shapes each face fits ([`face_votes`]).
    votes: Vec<(u32, usize, f64)>,
    indexes: Vec<RetypeIndex>,
    /// The shapes matched in the faces of the shapes beside them, by number.
    rescued: std::collections::HashSet<usize>,
    /// The ids of the letters read from one part of an image.
    split_letters: std::collections::HashSet<NodeId>,
    /// The shapes read as united letters, by number.
    united: std::collections::HashSet<usize>,
    /// What is left of the reading of the images' other ink: its `pieces` and `found` are above.
    other: inks::OtherInk,
    /// The selected images that are not read.
    not_read: Vec<NodeId>,
    /// Whether a limit left shapes out or unread.
    truncated: bool,
    installed: installed::Installed,
    /// The installed families that are not compared, since composite fonts hide them ([`installed::hidden_families`]).
    hidden: BTreeSet<String>,
}

/// `index` for the letters traced from images without the faces whose fits `installed` holds at `tolerance`
/// ([`match_installed_letters`] adds those), looked up by `wanted` and `near`. None when it has no such face.
fn without_letter_fits(
    db: &FontDb,
    index: &RetypeIndex,
    installed: &installed::Installed,
    tolerance: f64,
    wanted: &std::collections::BTreeSet<u64>,
    near: &[NearKey],
) -> Option<RetypeIndex> {
    let covered = |f: &Arc<vectorcraft_text::FontFace>| installed.covers_letters(f.id(), tolerance);
    let others = || index.faces().iter().filter(|f| !covered(f)).cloned();
    index.faces().iter().any(covered).then(|| RetypeIndex::build_near(db, others(), wanted, near).with_near_work(near_work()))
}

/// Matches `traced` (what [`retype_pieces`] gives for `asked`) with the fonts `type.retype` compares,
/// and reads the letters that touch, those united into one contour and those in the images' other ink.
/// `handed` is what a search of the installed fonts found ([`installed::handed`]); without it they are
/// searched here when `search_installed` is set. Only the composite fonts of `d` hide installed fonts. A
/// cancel stops it between the parts it reads.
fn match_shapes(
    db: &FontDb,
    d: &Document,
    (pieces, mut truncated, not_read): (Vec<Piece>, bool, Vec<NodeId>),
    asked: &Asked,
    handed: Option<installed::Installed>,
    search_installed: bool,
) -> Result<Matched> {
    let _fonts = db.lend_document_composite_fonts(&d.composite_fonts);
    let (tolerance, image_tolerance, united_tolerance) = asked.tolerances();
    // The letters in the images' other ink are matched on their own, after the others.
    let (pieces, others) = inks::split(pieces);
    let Lookup { groups, wanted, image_wanted, near: near_wanted } = Lookup::new(&pieces, tolerance, image_tolerance);
    // Near matches are taken, the outlines' or the traced letters' (see `first` below).
    let near = tolerance > 0.0 || (image_tolerance > 0.0 && pieces.iter().any(|pc| pc.image.is_some()));
    // Nothing to match (every shape stays an outline): no font is read.
    let keyed = !(wanted.is_empty() && near_wanted.is_empty());
    let cands = if keyed { candidate_faces(db, d, &asked.fonts, None) } else { vec![] };
    let mut compared: Vec<u32> = cands.iter().map(|f| f.id()).collect();
    let build = |faces: Vec<Arc<vectorcraft_text::FontFace>>| {
        if keyed { RetypeIndex::build_near(db, faces, &wanted, &near_wanted).with_near_work(near_work()) } else { RetypeIndex::default() }
    };
    let index = build(cands.clone());
    // Exact matches first; near ones, when allowed, only for a path with none. With a visible
    // fill, a glyph is kept only when it paints the area the shape paints under the shape's
    // fill rule. Each shape's parts (one, unless it holds several glyphs), each with its
    // candidates. `spent` is set once near matching runs out of comparisons.
    let without_fits = |index: &RetypeIndex, installed: &installed::Installed| {
        without_letter_fits(db, index, installed, image_tolerance, &image_wanted, &near_wanted)
    };
    let raster = handed.as_ref().and_then(|found| without_fits(&index, found));
    let raster = raster.as_ref().map(|ix| [ix]);
    let raster = raster.as_ref().map(|ix| ix.as_slice());
    let (mut found, RanOut { limited: mut spent, mut cut }) =
        match_pieces(&pieces, &groups, &[&index], tolerance, image_tolerance, raster, !others.is_empty());
    vectorcraft_doc::cancel::check()?;
    // Shapes no face matched are compared with the other loaded faces, then with the installed
    // fonts not loaded yet; or with what a search made off the UI thread found for them.
    // Outlines that only ran out of comparisons are compared again first, and keep what they match.
    let matched_again = match_cut_again(&pieces, &groups, &mut found, &cut, &index, tolerance)?;
    // Stroked letters may be the outside of a glyph, which no index holds: exact, so before a near match.
    let unmatched = |i: usize| pieces.get(i).is_some_and(|pc| !pc.keeps_outline) && found.get(i).is_some_and(|parts| outside::no_exact(parts));
    let mut outsides = outside::read(db, &pieces, unmatched, &cands, None)?;
    outsides.fill(&mut found);
    let left = left_shapes(&pieces, &groups, &found);
    // Handed-in faces supply their matches below. The loaded scan covers letters at the same tolerance.
    compared.extend(handed.iter().flat_map(|found| found.faces.iter().map(|f| f.id()).chain(found.scanned.iter().copied())));
    let (letter_faces, letters_left, limited) = loaded_rest_for_letters(db, &pieces, &found, image_tolerance, &compared)?;
    spent |= limited;
    // A split shape's glyphs may be spread over the candidates and the other faces. Near
    // matching spends an index's comparison budget, so with a tolerance the candidates are
    // indexed again for each search that has a split shape to look for.
    let again = |needed: bool| (needed && tolerance > 0.0).then(|| build(cands.clone()));
    let (more, installed) = match handed {
        Some(handed) => {
            let mut more = handed.faces.clone();
            // The shapes still left are compared with the loaded faces the search did not
            // compare: none, unless a face was loaded after it looked.
            let fresh = again(left.iter().any(|s| !s.groups.is_empty()));
            let (rest, _, _, limited) = installed::loaded_rest_for(db, &left, &[fresh.as_ref().unwrap_or(&index)], tolerance, &compared)?;
            spent |= limited || handed.spent;
            more.extend(rest);
            (more, handed)
        }
        None => {
            let fresh = again(left.iter().any(|s| !s.groups.is_empty()));
            let (mut more, done, kept, limited) = installed::loaded_rest_for(db, &left, &[fresh.as_ref().unwrap_or(&index)], tolerance, &compared)?;
            let left: Vec<installed::Sought> = left.into_iter().zip(done).filter(|(_, done)| !done).map(|(s, _)| s).collect();
            let installed = if search_installed {
                let fresh = again(left.iter().any(|s| !s.groups.is_empty()));
                let kept: Vec<RetypeIndex> = if tolerance > 0.0 { kept.iter().map(|ix| build(ix.faces().to_vec())).collect() } else { kept };
                let beside: Vec<&RetypeIndex> = std::iter::once(fresh.as_ref().unwrap_or(&index)).chain(&kept).collect();
                let letters = letters_to_search(&pieces, &letters_left, image_tolerance);
                let mut found = installed::search_left(db, &left, letters, &beside, tolerance)?;
                let (_, paths) = fonts::rank_paths(&pieces);
                complete_installed_letters(db, &paths, &mut found, image_tolerance, None, &beside, LETTER_REFIT_WORK)?;
                found
            } else {
                installed::Installed::default()
            };
            spent |= limited || installed.spent;
            more.extend(installed.faces.iter().cloned());
            (more, installed)
        }
    };
    // The faces found join the candidates, the way the loaded ones are matched (near matches
    // and split shapes included), and every shape is matched again with them all, so a shape
    // that matched already can take the face its neighbors found.
    let mut extra: Vec<Arc<vectorcraft_text::FontFace>> = vec![];
    for f in more.into_iter().chain(letter_faces) {
        if !cands.iter().chain(&extra).any(|k| k.id() == f.id()) {
            extra.push(f);
        }
    }
    let indexes: Vec<RetypeIndex> = if extra.is_empty() {
        vec![index]
    } else {
        // Near matching spends an index's comparison budget, so with near matches to take the
        // candidates are indexed again for this pass.
        let first = if near { build(cands) } else { index };
        let mut all = vec![first];
        all.extend(extra.chunks(vectorcraft_text::retype::MAX_FACES).map(|g| build(g.to_vec())));
        let raster: Vec<_> = all.iter().map(|ix| without_fits(ix, &installed)).collect();
        let raster: Vec<_> = all.iter().zip(&raster).map(|(ix, raster)| raster.as_ref().unwrap_or(ix)).collect();
        let every: Vec<&RetypeIndex> = all.iter().collect();
        let (matched, ran_out) = match_pieces(&pieces, &groups, &every, tolerance, image_tolerance, Some(&raster), !others.is_empty());
        found = matched;
        keep_matched_again(&mut found, matched_again);
        spent |= ran_out.limited;
        cut = ran_out.cut;
        vectorcraft_doc::cancel::check()?;
        all
    };
    // The stroked letters no glyph of the faces compared first is the outside for, in the faces found.
    let unmatched = |i: usize| {
        pieces.get(i).is_some_and(|pc| !pc.keeps_outline) && !outsides.holds(i) && found.get(i).is_some_and(|parts| outside::no_exact(parts))
    };
    let in_found = outside::read(db, &pieces, unmatched, &extra, None)?;
    outsides.extend(in_found);
    // The outlines to compare again, by id, since the letters read below change the numbers.
    let cut: std::collections::HashMap<NodeId, usize> =
        cut.into_iter().filter(|i| !outsides.holds(*i)).filter_map(|i| Some((pieces.get(i)?.id, i))).collect();
    match_installed_letters(&pieces, &mut found, &installed, image_tolerance);
    outsides.fill(&mut found);
    truncated |= outsides.limited_unmatched(&found);
    // The face most shapes match, so a glyph several fonts share is set in the same font as
    // the glyphs around it. Among faces that as many shapes match, the one whose glyphs fit
    // them closest in all (the least leftover distance summed over those shapes), so every
    // part that fits it takes the same face, exact matches as near ones. Simplified outlines
    // of one font can nearly fit another font's look-alike glyphs, some of them more closely.
    // A part's matches are all exact or all near, so the distances a face sums compare alike.
    let votes = face_votes(&found);
    // A shape no glyph matched may still be a glyph of the faces the other shapes fit.
    let build_shared =
        |faces, near: &[NearKey]| RetypeIndex::build_near(db, faces, &std::collections::BTreeSet::new(), near).with_near_work(near_work());
    let (mut rescued, remaining) = shared_face_matches(&pieces, &mut found, build_shared, tolerance, image_tolerance);
    spent |= remaining == Some(0);
    // Try the remaining image shapes as whole glyphs and as touching letters.
    let mut room = touching::Room::new(pieces.len());
    let loaded = || with_other_loaded(db, candidate_faces(db, d, &asked.fonts, None));
    let (apart, limited) = {
        let fitted: Vec<touching::Fitted> = found.iter().map(|parts| touching::fitted(parts)).collect();
        let search = touching::Search { db, d, pieces: &pieces, fitted: &fitted, script: None, tolerance: image_tolerance };
        touching::read(&search, &mut room, loaded)?
    };
    truncated |= limited;
    let (mut pieces, mut split_letters) = touching::separated(pieces, apart, None).renumbered(&mut found, &mut rescued);
    // In an image whose letters all touch, those read from its parts give the votes.
    let votes = Some(votes).filter(|v| !v.is_empty()).unwrap_or_else(|| face_votes(&found));
    // Try the outlines still unmatched as united letters, within what the images' first ink left of the limits.
    // The installed fonts come first, since a shape that a glyph of one fits whole is never cut.
    let (united, limited) = {
        let fitted: Vec<touching::Fitted> = found.iter().map(|parts| touching::fitted(parts)).collect();
        let search = touching::Search { db, d, pieces: &pieces, fitted: &fitted, script: None, tolerance: united_tolerance };
        united::read(&search, &mut room, false, loaded)?
    };
    truncated |= limited;
    let united = united::into_found(united, &votes, &mut found);
    // The letters of united shapes vote too, so their neighbors take the same font.
    let votes = if united.is_empty() { votes } else { face_votes(&found) };
    // The letters in the images' other ink take what is left of the limits.
    let mut other = {
        let read: Vec<bool> = found.iter().map(|parts| !parts.is_empty()).collect();
        let search = inks::Search { db, d, first: &pieces, read: &read, script: None, tolerance: image_tolerance, area: None };
        inks::read(&search, others, inks::Near::left(&near_wanted, &indexes), room, loaded)?
    };
    truncated |= other.limited;
    // The outlines cut short take what those letters left.
    let again = still_cut(&pieces, &groups, &cut, &united);
    let (new_votes, limited) = retry_cut(&pieces, &again, &mut found, &mut rescued, &indexes, &other, tolerance)?;
    spent |= limited;
    let votes = new_votes.unwrap_or(votes);
    truncated |= spent && is_left(&pieces, &found, &other.hidden, tolerance, image_tolerance);
    rescued.extend(other.rescued.iter().map(|i| i + pieces.len()));
    split_letters.extend(other.split_letters.drain());
    pieces.append(&mut other.pieces);
    found.append(&mut other.found);
    let hidden = if d.composite_fonts.is_empty() { BTreeSet::new() } else { installed::hidden_families(db, search_installed)? };
    Ok(Matched { pieces, found, votes, indexes, rescued, split_letters, united, other, not_read, truncated, installed, hidden })
}

/// The type `type.retype` sets, and what it reports with it.
struct Retyped {
    lines: Vec<Made>,
    /// The outlined shapes that stay as they are.
    unmatched: Vec<NodeId>,
    /// How many letters traced from images do not become type.
    letters_unmatched: usize,
    /// The selected images that are not read.
    not_read: Vec<NodeId>,
    /// Whether a limit left shapes out or unread, or kept a shape from joining its line.
    truncated: bool,
    installed: installed::Installed,
    /// The installed families that are not compared, since composite fonts hide them ([`installed::hidden_families`]).
    hidden: BTreeSet<String>,
}

impl Retyped {
    /// What `type.retype` says of the hidden families, each on its own ([`hidden_family_text`]).
    /// The list is empty when no shape and no letter stays as it is.
    fn warnings(&self) -> Vec<String> {
        if self.unmatched.is_empty() && self.letters_unmatched == 0 {
            return Vec::new();
        }
        self.hidden.iter().map(|family| hidden_family_text(family)).collect()
    }
}

/// The type for `traced`, the shapes of `d`: what [`match_shapes`] matches them with, set in lines.
fn retyped(
    db: &FontDb,
    d: &Document,
    traced: (Vec<Piece>, bool, Vec<NodeId>),
    asked: &Asked,
    handed: Option<installed::Installed>,
    search_installed: bool,
) -> Result<Retyped> {
    let matched = match_shapes(db, d, traced, asked, handed, search_installed)?;
    vectorcraft_doc::cancel::check()?;
    Ok(matched.set_in_lines(asked, d.setup.system_layout))
}

impl Matched {
    /// Sets the matched glyphs in lines, and stacks lines into one object where they belong together.
    fn set_in_lines(self, asked: &Asked, system_layout: bool) -> Retyped {
        let Matched { pieces, found, votes, indexes, rescued, split_letters, united, other, not_read, mut truncated, installed, hidden } = self;
        let (tolerance, image_tolerance, united_tolerance) = asked.tolerances();
        let united_pieces = || united.iter().filter_map(|i| pieces.get(*i));
        let mut lines: Vec<Line> = vec![];
        let mut unmatched = vec![];
        // An unmatched shape between glyphs ends the line: the type after it is painted after it.
        let mut open = false;
        let mut spacing: std::collections::HashMap<PartKey, GlyphMatch> = std::collections::HashMap::new();
        // How many glyphs each shape is: a shape of several becomes type only when all of them do.
        let mut glyphs_of: std::collections::HashMap<NodeId, usize> = std::collections::HashMap::new();
        for (i, (pc, parts)) in pieces.iter().zip(&found).enumerate() {
            // The inside of a letter in the other ink is part of that letter. It can come between two letters of
            // this ink in the order they are read, and does not end their line.
            let inside_letter = other.hidden.contains(&i);
            let is_united = united.contains(&i);
            // Keep the wider placement tolerance within this shape when the command omits tolerance.
            let own_line = is_united && (tolerance < united_tolerance || united::needs_own_line(pc));
            open &= !pc.after_barrier && !own_line;
            if inside_letter {
                continue;
            }
            if parts.is_empty() {
                unmatched.push(pc.id);
                open = false;
                continue;
            }
            let (votes, indexes) = if pc.other.is_some() { (&other.votes, &other.indexes) } else { (&votes, &indexes) };
            let rank = |face: u32| votes.iter().find(|(f, ..)| *f == face).map_or((0, f64::INFINITY), |v| (v.1, v.2));
            // Most votes, then the least summed distance, then the first (the matches come upright and
            // closest first).
            let ranked = |(i, a): &(usize, &GlyphMatch), (j, b): &(usize, &GlyphMatch)| {
                let ((va, da), (vb, db)) = (rank(a.face.id()), rank(b.face.id()));
                va.cmp(&vb).then(db.total_cmp(&da)).then(j.cmp(i))
            };
            glyphs_of.insert(pc.id, parts.len());
            // The command's matching tolerance for this kind of shape.
            let tol = if pc.image.is_some() { image_tolerance } else { tolerance };
            let slack = united::line_slack(pc, tol, is_united.then_some(united_tolerance));
            for ms in parts {
                // The part's candidates in the face most shapes fit (see `ranked`).
                let face = ms.iter().enumerate().max_by(ranked).map(|(_, m)| m.face.id());
                let mut cands: Vec<GlyphMatch> = ms.iter().filter(|m| Some(m.face.id()) == face).cloned().collect();
                // A shape matched in its neighbors' faces joins the line in the line's face when it
                // has a glyph there that fits; a line it starts takes the face most shapes fit.
                let mut joined = lines.last_mut().filter(|_| open).is_some_and(|l| {
                    let line_face = l.face.id();
                    if rescued.contains(&i) && Some(line_face) != face {
                        let own: Vec<GlyphMatch> = ms.iter().filter(|m| m.face.id() == line_face).cloned().collect();
                        if !own.is_empty() && join(l, pc, &own) {
                            cands = own;
                            return true;
                        }
                    }
                    join(l, pc, &cands)
                });
                if !joined
                    && open
                    && parts.len() == 1
                    && !split_letters.contains(&pc.id)
                    && let Some(own) = lines.last_mut().and_then(|l| join_in_line_face(l, pc, ms, indexes, tol, &mut truncated))
                {
                    joined = true;
                    cands = own;
                }
                // A part that joined a line, perhaps as a mark, that is also another character, in
                // that face or else in the face most shapes fit of those it is a character in: the
                // character, should a split leave the part first on a line ([`verified`]). Kept by
                // the glyph the part joined as, since the parts of a compound path share its id.
                let is_mark = |m: &GlyphMatch| vectorcraft_text::retype::is_combining_mark(m.ch);
                if joined
                    && cands.iter().any(is_mark)
                    && let Some(m) = cands
                        .iter()
                        .find(|m| !is_mark(m))
                        .or_else(|| ms.iter().enumerate().filter(|(_, m)| !is_mark(m)).max_by(ranked).map(|(_, m)| m))
                    && let Some(at) = lines.last().and_then(|l| l.matches.last())
                {
                    spacing.insert(part_key(pc.id, at), m.clone());
                }
                if !joined {
                    // A part that is only marks in that face may be another character in a face
                    // fewer shapes fit: it starts its line in the one of those most shapes fit.
                    let started = new_line(pc, &cands, slack).or_else(|| {
                        let face = ms.iter().enumerate().filter(|(_, m)| !is_mark(m)).max_by(ranked).map(|(_, m)| m.face.id());
                        let cands: Vec<GlyphMatch> = ms.iter().filter(|m| Some(m.face.id()) == face).cloned().collect();
                        new_line(pc, &cands, slack)
                    });
                    match started {
                        Some(l) => lines.push(l),
                        // Only combining marks: no line starts with one, so the shape stays an
                        // outline (a shape of several glyphs then is not whole type, see
                        // `partial_lines`) and the glyph after it starts the next line.
                        None => {
                            unmatched.push(pc.id);
                            open = false;
                            continue;
                        }
                    }
                }
                open = true;
            }
            open &= !own_line;
        }
        // A lone one-contour glyph (a period, a hyphen, a bullet) is too plain to tell from drawn
        // art (a dot, a bar): beside other shapes, the other glyphs of a split compound path
        // included, it stays an outline. Selected on its own, it is what was asked for. Lone means
        // alone on its baseline as the outlines lie, before the layout check splits lines (tracking
        // and manual kerning split them glyph by glyph). A letter traced from an image was asked for
        // with the image, alone on its line or not.
        let lone_pieces = lone_pieces(&lines, &united_pieces().map(|pc| pc.id).collect(), united_tolerance);
        // Each line's tracking is measured with nine layouts at most: the line as read (its
        // characters), its glyphs without and with one space between them (three times its
        // glyphs) and six tracked readings of at most 64 spaces in each gap (390 times its
        // glyphs), so every line has what its measure can take.
        let mut budget =
            lines.iter().map(|l| l.text.chars().count().saturating_add(l.pieces.len().saturating_mul(393))).fold(256usize, usize::saturating_add);
        let mut lines: Vec<Line> = lines.into_iter().map(|l| l.tracked(system_layout, &mut budget)).collect();
        share_tracking(&mut lines, system_layout);
        let mut lines = verified(lines, system_layout, &spacing, &mut unmatched);
        let ids: Vec<_> = lines.iter().map(|l| l.pieces.clone()).collect();
        let dropped = united::painted_apart(&ids, united_pieces());
        drop_lines(&mut lines, &dropped, &mut unmatched);
        drop_incomplete_lines(&mut lines, &pieces, &glyphs_of, &lone_pieces, &mut unmatched);
        // A shape of several glyphs is reported once, and not when it became type.
        let kept: std::collections::HashSet<NodeId> = lines.iter().flat_map(|l| l.pieces.iter().copied()).collect();
        let mut seen = std::collections::HashSet::new();
        unmatched.retain(|id| !kept.contains(id) && seen.insert(*id));
        // Letters traced from images are no objects: they are counted, not listed.
        let letters: std::collections::HashSet<NodeId> = pieces.iter().filter(|pc| pc.image.is_some()).map(|pc| pc.id).collect();
        let (letters_unmatched, unmatched): (Vec<NodeId>, Vec<NodeId>) = unmatched.into_iter().partition(|id| letters.contains(id));
        let at: std::collections::HashMap<NodeId, usize> = pieces.iter().enumerate().map(|(i, pc)| (pc.id, i)).collect();
        // Lines split from one compound path share its shape, with nothing between them.
        let follows = |a: NodeId, b: NodeId| match (at.get(&a), at.get(&b)) {
            (Some(i), Some(j)) => *j == *i || (*j == i + 1 && pieces.get(*j).is_some_and(|pc| !pc.after_barrier)),
            _ => false,
        };
        // Joining lines takes at most four tries' work per glyph (see [`Block::made`]), with room
        // for small blocks.
        let mut budget = lines.iter().map(|l| l.pieces.len()).fold(0usize, usize::saturating_add).saturating_mul(24).saturating_add(256);
        let mut lines = blocks(lines, follows, system_layout, &mut budget);
        for line in lines.iter_mut().filter(|line| line.image.is_some()) {
            let fills: Vec<_> = line.pieces.iter().map(|id| at.get(id).and_then(|&i| pieces.get(i)?.sampled.as_ref()?.fill())).collect();
            apply_image_ink(&mut line.t, &fills);
        }
        Retyped { lines, unmatched, letters_unmatched: letters_unmatched.len(), not_read, truncated, installed, hidden }
    }
}

/// The error of `type.retype` when no shape becomes type: how many were compared, what the limits left out, and the
/// hidden families.
fn nothing_set(retyped: &Retyped) -> EngineError {
    let limit = limits_reached(retyped.truncated, retyped.installed.skipped);
    let checked = retyped.unmatched.len() + retyped.letters_unmatched;
    let message = format!("Retype: no selected shape matches a glyph of an available font ({checked} checked){limit}");
    let warnings = retyped.warnings();
    if warnings.is_empty() { EngineError::Other(message) } else { EngineError::Other(format!("{message}; {}", warnings.join("; "))) }
}

fn retype(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.retype";
    let asked = Asked::new(p)?;
    let search_installed = installed::wanted(C, p)?;
    let roots = selected_roots(s)?;
    let db = FontDb::global();
    let retyped = match installed::read(s, db, &roots, None, &installed::Ask::Type(asked.clone()), search_installed) {
        Some(installed::Matches::Type(retyped)) => *retyped,
        _ => {
            let handed = installed::handed(s, C, None);
            let d = &s.doc()?.doc;
            retyped(db, d, retype_pieces(d, &roots, Some(asked.threshold))?, &asked, handed, search_installed)?
        }
    };
    if retyped.lines.is_empty() {
        return Err(nothing_set(&retyped));
    }
    let warnings = retyped.warnings();
    let Retyped { lines, unmatched, letters_unmatched, not_read, truncated, installed, .. } = retyped;
    let made = s.edit("Retype", |d, sel| {
        // The layers as they were, for the Text Wrap check below.
        let before = lines.iter().any(|l| l.point.is_some()).then(|| d.clone());
        let mut ids = vec![];
        let mut emptied = vec![];
        // Every line's type goes in before the shapes go: a shape of several glyphs is the first
        // shape of more than one line. Each goes just before its first shape, so lines from one
        // shape keep their order. The lines of an image go above it, in order.
        let mut above: std::collections::HashMap<NodeId, usize> = std::collections::HashMap::new();
        for l in &lines {
            let Some(first) = l.pieces.first() else { continue };
            let (par, idx, _) = match l.image {
                Some(img) => {
                    let (par, idx, depth) = d.position(img).ok_or(EngineError::NoNode(img))?;
                    let n = above.entry(img).or_default();
                    *n += 1;
                    (par, idx + *n, depth)
                }
                None => d.position(*first).ok_or(EngineError::NoNode(*first))?,
            };
            let id = d.alloc_id();
            let mut node = Node::new(id, NodeKind::Text(Box::new(l.t.clone())));
            // The glyphs' own transparency (the group's, kept, still applies over it).
            node.opacity = l.opacity;
            node.blend = l.blend;
            // Type made of a clipping path alone clips in its place.
            if l.image.is_none() {
                super::object::mark_replacement(d, &l.pieces, &mut node);
            }
            d.insert(par, idx, node)?;
            ids.push(id);
        }
        let mut removed = std::collections::HashSet::new();
        // An image's letters are no objects: the image stays.
        for pc in lines.iter().filter(|l| l.image.is_none()).flat_map(|l| l.pieces.iter()) {
            if !removed.insert(*pc) {
                continue;
            }
            if let Some((Some(parent), _, _)) = d.position(*pc) {
                emptied.push(parent);
            }
            d.remove(*pc)?;
        }
        // A group left holding only the new type (Create Outlines' group) gives way to it, unless
        // the group has transparency, effects, a mask or a name of its own, which then keep
        // applying to the type inside it. A group left empty goes.
        emptied.sort_unstable();
        emptied.dedup();
        for g in emptied {
            let Some(n) = d.node(g) else { continue };
            let NodeKind::Group { children, clip: false } = &n.kind else { continue };
            let plain = n.opacity == 1.0
                && n.blend == vectorcraft_color::BlendMode::Normal
                && *n.appearance == Appearance::default()
                && n.name.is_none()
                // Its mask, Attributes note and the rest of what few objects have stay with it.
                && {
                    let mut ex = n.extras().clone();
                    ex.type_outlines = false;
                    ex == vectorcraft_doc::NodeExtras::default()
                }
                // Isolation and knockout change how the group composites its type.
                && !n.isolate
                && n.knockout == vectorcraft_doc::Knockout::default()
                && !n.knockout_shape;
            let only_type = children.iter().all(|c| ids.contains(&c.id));
            if children.is_empty() {
                d.remove(g)?;
            } else if plain && only_type {
                let mut kids: Vec<Arc<Node>> = children.clone();
                let (par, idx, _) = d.position(g).ok_or(EngineError::NoNode(g))?;
                if let [only] = kids.as_mut_slice() {
                    super::object::mark_replacement(d, &[g], Arc::make_mut(only));
                }
                d.remove(g)?;
                for (i, k) in kids.into_iter().enumerate() {
                    d.insert(par, idx + i, (*k).clone())?;
                }
            }
        }
        // Text Wrap objects above new area type flow it once the edit is done: area type they
        // would move a glyph of becomes the point type that draws it in place.
        if let Some(before) = &before {
            // Worked out on a copy, so the edit's own Text Wrap refresh still sees every other
            // area type whose wrap changes, and only on the layers this edit changed, as that
            // refresh is. The copy holds only the changed layers while the work is counted; past
            // the limit, the new area type is not flowed and all of it becomes its point type.
            let mut probe = d.clone();
            let all = std::mem::take(&mut probe.layers);
            probe.layers = all
                .iter()
                .enumerate()
                .filter(|(i, layer)| {
                    // As resolve_wrap tells an unchanged layer: the same layer at its index first.
                    !(before.layers.get(*i).is_some_and(|b| Arc::ptr_eq(b, layer))
                        || before.layers.iter().any(|b| b.id == layer.id && Arc::ptr_eq(b, layer)))
                })
                .map(|(_, layer)| layer.clone())
                .collect();
            let units = vectorcraft_doc::text::wrap_copy_units(&probe);
            let flowed = units <= max_wrap_work();
            probe.layers = all;
            if flowed && units > 0 {
                vectorcraft_doc::text::resolve_wrap(Some(before), &mut probe);
            }
            // With nothing to copy, no area type on those layers has a wrap shape.
            for (l, id) in lines.iter().zip(&ids).filter(|_| units > 0) {
                let Some(point) = &l.point else { continue };
                let Some(NodeKind::Text(t)) = probe.node(*id).map(|n| &n.kind) else { continue };
                if flowed && (t.wrap.is_empty() || first_mismatch(t, &l.matches, l.size, l.slack).is_none()) {
                    continue;
                }
                if let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) {
                    **t = point.clone();
                }
            }
        }
        // An image whose text became type leaves the selection: Retype again does not set it twice.
        let read: std::collections::HashSet<NodeId> = lines.iter().filter_map(|l| l.image).collect();
        let mut keep: Vec<NodeId> = roots.iter().copied().filter(|r| d.node(*r).is_some() && !read.contains(r)).collect();
        keep.extend(&ids);
        sel.set(keep);
        Ok(ids)
    })?;
    let d = &s.doc()?.doc;
    let area =
        |id: &NodeId| matches!(d.node(*id).map(|n| &n.kind), Some(NodeKind::Text(t)) if matches!(t.kind, vectorcraft_doc::TextKind::Area { .. }));
    let mut reply = json!({
        "ids": made.iter().map(|i| i.0).collect::<Vec<_>>(),
        "texts": lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>(),
        "fonts": lines
            .iter()
            .zip(&made)
            .map(|(l, id)| {
                let score = l.matches.iter().map(GlyphMatch::score).fold(1.0, f64::min);
                json!({
                    "family": l.face.family,
                    "style": l.face.style,
                    "size": l.size,
                    "tracking": l.tracking,
                    "leading": l.leading,
                    "area": area(id),
                    "score": (score * 1000.0).round() / 1000.0,
                })
            })
            .collect::<Vec<_>>(),
        "unmatched": unmatched.iter().map(|i| i.0).collect::<Vec<_>>(),
        "imageLettersUnmatched": letters_unmatched,
        "imagesNotRead": not_read.iter().map(|i| i.0).collect::<Vec<_>>(),
        "truncated": truncated,
        "installed": installed.json(),
    });
    if !warnings.is_empty() {
        reply["warning"] = json!(warnings.join("; "));
        reply["warningDetails"] = json!(warnings);
    }
    Ok(reply)
}

/// The shapes of `pieces` that may become type and that `found` holds no part for, each with its
/// contour groups from `groups`. Letters traced from an image are left out: they are matched at a
/// tolerance of their own ([`letters_to_search`]).
fn left_shapes<'a>(pieces: &'a [Piece], groups: &'a [Vec<BezPath>], found: &[Vec<Vec<GlyphMatch>>]) -> Vec<installed::Sought<'a>> {
    pieces
        .iter()
        .zip(groups)
        .zip(found)
        .filter(|((pc, _), parts)| !pc.keeps_outline && pc.image.is_none() && parts.is_empty())
        .map(|((pc, g), _)| installed::Sought {
            path: &pc.path,
            groups: g,
            fill: pc.filled.then_some(pc.nonzero),
            once: paints_once(pc.opacity, pc.blend, &pc.appearance),
            stroked: outside::is_stroked(pc),
        })
        .collect()
}

/// Loaded faces, the letters traced from images that none of them matches, and whether near matching
/// ran out of comparisons.
type LetterFaces<'a> = (Vec<Arc<vectorcraft_text::FontFace>>, Vec<&'a Piece>, bool);

/// Whether a match is a glyph a line can start with: a combining mark is not.
fn starts_line(m: &GlyphMatch) -> bool {
    !vectorcraft_text::retype::is_combining_mark(m.ch)
}

/// The loaded faces that type can be set in and that are not among `compared` (those past the
/// [`vectorcraft_text::retype::MAX_FACES`] a Retype compares first) whose glyphs match a letter of
/// `pieces` traced from an image that `found` holds no part for, or combining marks alone
/// ([`traced_candidates`] at `tolerance`), indexed that many faces at a time, those letters that
/// none of them matches with more than marks, and whether an index ran out of comparisons. A cancel
/// stops it between those groups.
fn loaded_rest_for_letters<'a>(
    db: &FontDb,
    pieces: &'a [Piece],
    found: &[Vec<Vec<GlyphMatch>>],
    tolerance: f64,
    compared: &[u32],
) -> Result<LetterFaces<'a>> {
    let open = |pc: &Piece, parts: &[Vec<GlyphMatch>]| !pc.keeps_outline && pc.in_first_ink() && !parts.iter().flatten().any(starts_line);
    let mut left: Vec<&Piece> = pieces.iter().zip(found).filter(|(pc, parts)| open(pc, parts)).map(|(pc, _)| pc).collect();
    let mut out: Vec<Arc<vectorcraft_text::FontFace>> = vec![];
    let mut spent = false;
    if left.is_empty() {
        return Ok((out, left, spent));
    }
    let (keys, near) = lookup_keys(left.iter().map(|pc| (&pc.path, &[][..])), tolerance);
    if keys.is_empty() && near.is_empty() {
        return Ok((out, left, spent));
    }
    let rest: Vec<Arc<vectorcraft_text::FontFace>> = installed::usable_faces(db).into_iter().filter(|f| !compared.contains(&f.id())).collect();
    for group in rest.chunks(vectorcraft_text::retype::MAX_FACES) {
        if left.is_empty() {
            break;
        }
        vectorcraft_doc::cancel::check()?;
        let index = RetypeIndex::build_near(db, group.iter().cloned(), &keys, &near).with_near_work(near_work());
        left.retain(|pc| {
            let ms = traced_candidates(&[&index], &pc.path, tolerance);
            for m in &ms {
                if !out.iter().any(|f| f.id() == m.face.id()) {
                    out.push(m.face.clone());
                }
            }
            !ms.iter().any(starts_line)
        });
        spent |= is_spent(&index);
    }
    Ok((out, left, spent))
}

/// For a search made away from the command: the loaded faces whose glyphs match a letter of `pieces`
/// traced from an image at `tolerance` (those of `first`, then for the letters left the loaded faces
/// that are not among `compared`), each once, the letters to search the installed fonts for
/// ([`letters_to_search`]), and whether near matching ran out of comparisons.
fn letters_in_loaded<'a>(
    db: &FontDb,
    pieces: &'a [Piece],
    first: &[Arc<vectorcraft_text::FontFace>],
    tolerance: f64,
    compared: &[u32],
) -> Result<(Vec<Arc<vectorcraft_text::FontFace>>, installed::Letters<'a>, bool)> {
    let letter = |pc: &Piece| !pc.keeps_outline && pc.in_first_ink();
    let (keys, near) = lookup_keys(pieces.iter().filter(|pc| letter(pc)).map(|pc| (&pc.path, &[][..])), tolerance);
    // No letter could match a glyph.
    if keys.is_empty() && near.is_empty() {
        return Ok((vec![], installed::Letters::new(&[], tolerance, false), false));
    }
    let index = RetypeIndex::build_near(db, first.iter().cloned(), &keys, &near).with_near_work(near_work());
    let mut found: Vec<Vec<Vec<GlyphMatch>>> = vec![];
    for pc in pieces {
        vectorcraft_doc::cancel::check()?;
        let ms = if letter(pc) { traced_candidates(&[&index], &pc.path, tolerance) } else { vec![] };
        found.push(if ms.is_empty() { vec![] } else { vec![ms] });
    }
    let (rest, left, spent) = loaded_rest_for_letters(db, pieces, &found, tolerance, compared)?;
    let mut seen = std::collections::HashSet::new();
    let faces = found.into_iter().flatten().flatten().map(|m| m.face).chain(rest).filter(|f| seen.insert(f.id())).collect();
    Ok((faces, letters_to_search(pieces, &left, tolerance), spent || is_spent(&index)))
}

/// The letters traced from images that the installed fonts are searched for at `tolerance`: `left`,
/// those that no loaded face matches. One letter left of an image's several is none: letters that
/// touch, or a mark in the image, are more often what is left than a letter of another font, and
/// would be set in whichever font comes close.
fn letters_to_search<'a>(pieces: &'a [Piece], left: &[&Piece], tolerance: f64) -> installed::Letters<'a> {
    let mut counts: std::collections::HashMap<NodeId, (usize, usize)> = std::collections::HashMap::new();
    let searched = |pc: &Piece| pc.image.filter(|_| !pc.keeps_outline && !vectorcraft_text::retype::is_plain(&pc.path));
    for image in pieces.iter().filter(|pc| pc.in_first_ink()).filter_map(|pc| pc.image) {
        counts.entry(image).or_default().0 += 1;
    }
    for image in left.iter().filter_map(|pc| searched(pc)) {
        counts.entry(image).or_default().1 += 1;
    }
    let left: std::collections::HashSet<_> = left.iter().map(|pc| std::ptr::from_ref(*pc)).collect();
    // The slots number the letters as [`fonts::rank_paths`] lists them.
    let samples = pieces.iter().filter(|pc| pc.in_first_ink()).enumerate().filter_map(|(slot, pc)| {
        let image = searched(pc)?;
        let &(total, remaining) = counts.get(&image)?;
        (left.contains(&std::ptr::from_ref(pc)) && (total == 1 || remaining >= 2)).then_some(installed::Sample {
            slot,
            path: &pc.path,
            image,
            only: total == 1,
        })
    });
    installed::Letters::sample(samples, tolerance, false)
}

#[cfg(test)]
#[path = "retype_tests.rs"]
mod tests;
