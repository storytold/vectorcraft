//! Type with an Art brush on a stroke of its own, compared with its drawn look.
//!
//! An Art brush bends its art once along each contour of the letters, from where the contour starts
//! and the way it runs. The editing data doesn't hold those: it names the brush and holds what the
//! brush drew. So the type is drawn with the brush, and it takes the place of its look only where the
//! two draw alike. The writer makes the same comparison before it writes the type with its brush
//! ([`crate::ai_editing`]).

use std::collections::{BTreeSet, HashMap};

use kurbo::Rect;
use vectorcraft_brush::{Brush, BrushKind};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Node, NodeId, NodeKind, StrokeLayer, TextObject};
use vectorcraft_effects::EffectWork;

use super::envelope::{Shared, Spent, WeighedStroke, alike_over};

/// The most strokes of type with an Art brush that one import draws to check against their drawn
/// looks; type past them keeps its look.
pub const MAX_BRUSHED_TYPE: usize = 256;
/// The most objects and anchors of brush art that those checks draw in one import: as many as the
/// brushes of one file may hold.
pub const MAX_BRUSHED_ART: usize = 250_000;
/// The most bytes of text that one import lays out to find what the frames of threads with such
/// strokes show, the story of a thread counted once for each frame and once more.
pub const MAX_FLOWED_TEXT: usize = 4_000_000;

#[cfg(any(test, feature = "work-count"))]
thread_local! {
    /// How many strokes with an Art brush have been drawn on this thread to check them.
    pub static BRUSH_CHECKS_MADE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The strokes that `appearance`, on type, draws with an Art brush (`is_art` tells one by its name),
/// by their places among its fills and strokes. `None` when there is one and the comparison isn't
/// made: the appearance has effects, on the type or on a fill or stroke that shows, or dashes aligned
/// to corners and path ends.
pub fn art_strokes(appearance: &Appearance, is_art: impl Fn(&str) -> bool) -> Option<Vec<usize>> {
    // One at 0% opacity draws nothing to weigh.
    let shows = |s: &StrokeLayer| s.visible && s.opacity > 0.0 && s.width > 0.0 && !s.paint.is_none();
    let art = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if shows(s) && s.brush.as_deref().is_some_and(&is_art));
    let strokes: Vec<usize> = appearance.items.iter().enumerate().filter(|(_, i)| art(i)).map(|(at, _)| at).collect();
    if strokes.is_empty() {
        return Some(strokes);
    }
    let shows_effects = appearance.effects.iter().chain(appearance.items.iter().filter(|i| i.visible()).flat_map(|i| i.effects())).any(|e| e.visible);
    let aligned = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.dash.as_ref().is_some_and(|d| d.align_corners && d.is_dashed()));
    (!shows_effects && !appearance.items.iter().any(aligned)).then_some(strokes)
}

/// Does type `text` of `doc`, shown and opaque, draw under `appearance` as `drawn`, its drawn look,
/// does, with the brushes that `named` gives by name? Each of its strokes with an Art brush is weighed
/// against the pixels where it shows ([`WeighedStroke`]): art too thin to tell apart there, or hidden
/// by the other paints, isn't alike. The brush art comes off `room` before the two are drawn, once
/// for each stroke weighed, and type whose art doesn't fit there isn't alike. What geometry effects in
/// the tiles of its patterns make comes off `work` the same way. Both are drawn on `layer`, an id no
/// other node has.
pub fn draws_as_look<'b>(
    doc: &Document,
    named: &dyn Fn(&str) -> Option<&'b Brush>,
    text: &Node,
    appearance: &Appearance,
    drawn: &Node,
    layer: NodeId,
    (room, work): (&mut usize, &mut EffectWork),
) -> bool {
    if !matches!(text.kind, NodeKind::Text(_)) || *room == 0 {
        return false;
    }
    let names: BTreeSet<&str> = appearance.items.iter().filter(|i| i.visible() && !i.paint().is_none()).filter_map(brush_name).collect();
    let Some(brushes) = names.into_iter().map(named).collect::<Option<Vec<&Brush>>>() else { return false };
    let Some(strokes) = art_strokes(appearance, |name| named(name).is_some_and(|b| matches!(b.kind, BrushKind::Art(_)))) else { return false };
    let mut live = text.clone();
    live.appearance = appearance.clone().into();
    let mut weighed = vec![];
    for &at in &strokes {
        let Some((stroke, brush)) = brushed_stroke(appearance, at).and_then(|(s, name)| Some((s, named(name)?))) else { return false };
        let Some(stroke) = WeighedStroke::new(text, appearance, at, art_width(brush, stroke)) else { return false };
        weighed.push(stroke);
    }
    let Some(reach) = art_reach(doc, &live, &strokes, named, room) else { return false };
    let reach = craft_geom::union_opt(live.visual_bounds(), reach);
    let brushes: Vec<Brush> = brushes.into_iter().cloned().collect();
    let shared = Shared { patterns: &doc.patterns, images: &doc.images, brushes: &brushes, ppi: doc.raster_effects_ppi };
    let mut spent = Spent::with_work(*work);
    let alike = weighed.iter().all(|stroke| {
        #[cfg(any(test, feature = "work-count"))]
        BRUSH_CHECKS_MADE.set(BRUSH_CHECKS_MADE.get() + 1);
        alike_over(&live, drawn, reach, Some(stroke), layer, &shared, &mut spent)
    });
    *work = spent.work;
    alike
}

/// Does type `text` draw nothing, whatever its fills and strokes: does it show no letters, inline
/// graphics or painted frame? So does a frame that its thread's story doesn't reach. Its Art brushes
/// have nothing to draw, and it draws as an empty look does.
pub fn shows_nothing(text: &Node) -> bool {
    let mut bare = text.clone();
    bare.appearance = Appearance::default().into();
    matches!(&text.kind, NodeKind::Text(t) if t.runs.iter().all(|r| r.inline.is_none()))
        && vectorcraft_effects::outline_text(&bare).is_some_and(|art| art.children().is_some_and(|c| c.is_empty()))
}

/// The name of the brush on `item`, a stroke with one.
fn brush_name(item: &AppearanceItem) -> Option<&str> {
    match item {
        AppearanceItem::Stroke(s) => s.brush.as_deref(),
        AppearanceItem::Fill(_) => None,
    }
}

/// The stroke at `at` in `appearance`, with the name of its brush.
fn brushed_stroke(appearance: &Appearance, at: usize) -> Option<(&StrokeLayer, &str)> {
    match appearance.items.get(at)? {
        AppearanceItem::Stroke(s) => Some((s, s.brush.as_deref()?)),
        AppearanceItem::Fill(_) => None,
    }
}

/// How wide `brush`, an Art brush, draws its art across `stroke` where the stroke is widest: by the
/// stroke's own settings for the brush, and by its width profile only where the brush follows it.
fn art_width(brush: &Brush, stroke: &StrokeLayer) -> f64 {
    // Settings that don't read leave the brush as it is, as they do where it is drawn.
    let set = if stroke.brush_options.is_empty() { None } else { brush.with_stroke_options(&stroke.brush_options).ok() };
    let BrushKind::Art(art) = &set.as_ref().unwrap_or(brush).kind else { return 0.0 };
    let across = art.art.geometric_bounds().map_or(0.0, |b| b.height());
    let widest = stroke.profile.as_ref().filter(|_| stroke.brush_uses_width_profile).map_or(1.0, |p| p.widest());
    across * art.unrecorded_width(stroke) / 100.0 * stroke.width * widest
}

/// The bounds of the art that the strokes at `strokes` in type `live` draw with the brushes `named`
/// gives. The art comes off `room` as it is made, once for each of those strokes, since each
/// comparison draws all of them. `None` when a stroke draws nothing or `room` runs out.
fn art_reach<'b>(
    doc: &Document,
    live: &Node,
    strokes: &[usize],
    named: &dyn Fn(&str) -> Option<&'b Brush>,
    room: &mut usize,
) -> Option<Option<Rect>> {
    let outlines = vectorcraft_effects::outline_text(live)?;
    // Every stroke of the type's own paints the outline of all its letters.
    let letters = outlines.children()?.iter().rev().find(|c| c.appearance.items.iter().any(|i| brush_name(i).is_some()))?;
    let letters = letters.path_data()?.to_bezpath();
    let mut reach = None;
    for &at in strokes {
        let (stroke, name) = brushed_stroke(&live.appearance, at)?;
        let share = *room / strokes.len().max(1);
        if share == 0 {
            return None;
        }
        let mut left = share;
        let pieces = vectorcraft_brush::stroke_pieces_within(doc, named(name)?, &letters, stroke, &mut left);
        *room = room.saturating_sub((share - left) * strokes.len());
        if left == 0 || pieces.is_empty() {
            return None;
        }
        reach = pieces.iter().filter_map(|p| p.visual_bounds()).fold(reach, |all, b| craft_geom::union_opt(all, Some(b)));
    }
    Some(reach)
}

/// What is left of `room` bytes of text ([`MAX_FLOWED_TEXT`]) once the story of the thread of frames
/// `texts` is laid out through them: `None` when it doesn't fit.
pub fn flow_left(room: usize, texts: &[&TextObject]) -> Option<usize> {
    let bytes: usize = texts.iter().flat_map(|t| &t.runs).map(|r| r.text.len()).sum();
    room.checked_sub(bytes.max(1).saturating_mul(texts.len() + 1))
}

/// The frames `wanted` of `doc`'s threads, each with the part of its story that it shows. During an
/// import the first frame of a thread holds the whole story. A thread whose text doesn't fit in what
/// [`MAX_FLOWED_TEXT`] leaves, or has ruby, has no frame here.
pub(super) fn flowed_frames(doc: &Document, wanted: &BTreeSet<NodeId>) -> HashMap<NodeId, Node> {
    use vectorcraft_text::thread;
    let db = vectorcraft_text::FontDb::global();
    let (mut flowed, mut room) = (HashMap::new(), MAX_FLOWED_TEXT);
    for ids in doc.text_threads.iter().filter(|ids| ids.iter().any(|id| wanted.contains(id))) {
        let frame = |id: &NodeId| {
            let node = doc.node(*id)?;
            let NodeKind::Text(text) = &node.kind else { return None };
            text.ruby.is_empty().then_some((node, &**text))
        };
        let Some((nodes, texts)) = ids.iter().map(frame).collect::<Option<(Vec<_>, Vec<_>)>>() else { continue };
        let Some(left) = flow_left(room, &texts) else { continue };
        room = left;
        let story = thread::story(&texts);
        let mut slices = thread::distribute(db, &texts, &thread::runs_to_fit(&story, &texts), &thread::story_paras(&texts, &[]));
        thread::place_paints(&mut slices, &story, &texts, texts.iter().map(|t| t.xf));
        for (node, slice) in nodes.into_iter().zip(slices).filter(|(n, _)| wanted.contains(&n.id)) {
            let mut frame = node.clone();
            let NodeKind::Text(text) = &mut frame.kind else { continue };
            text.runs = slice.runs;
            text.set_paragraph_styles(slice.paras);
            (text.first_para_continues, text.list_count, text.list_level_counts) = (slice.continues, slice.list_count, slice.list_level_counts);
            let (laid, ink) = vectorcraft_text::layout_and_ink(db, text);
            (text.cached_bounds, text.cached_baselines, text.cached_ink) = (Some(laid.bounds), laid.baselines(), Some((laid.bounds, ink)));
            flowed.insert(node.id, frame);
        }
    }
    flowed
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::shapes;
    use kurbo::Point;
    use vectorcraft_brush::{ArtBrush, Colorization};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, Dash, Effect, FillLayer, TextKind};

    use super::super::envelope::{DashedLook, WarpedType};
    use super::*;

    /// The brush "Ribbon": a black bar 40 long and 8 across, in Tints.
    fn ribbon() -> Brush {
        let mut fill = Appearance::default();
        fill.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
        let art = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 8.0)), fill);
        let brush = BrushKind::Art(ArtBrush { art, colorization: Colorization::Tints, ..ArtBrush::default() });
        Brush { name: "Ribbon".into(), kind: brush }
    }

    /// "HI" at 40 points.
    fn text() -> Node {
        let style = CharStyle { size: 40.0, ..Default::default() };
        Node::new(NodeId(5), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "HI", style))))
    }

    /// `strokes` red strokes `width` wide with the brush "Ribbon".
    fn ribbons(width: f64, strokes: usize) -> Appearance {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), width);
        stroke.brush = Some("Ribbon".into());
        Appearance { items: vec![AppearanceItem::Stroke(stroke); strokes], ..Default::default() }
    }

    /// What `appearance` draws on [`text`], as its outlines.
    fn look(appearance: &Appearance) -> Node {
        let mut painted = text();
        painted.appearance = appearance.clone().into();
        vectorcraft_effects::outline_text(&painted).unwrap()
    }

    fn alike(drawn: &Node, appearance: &Appearance, room: &mut usize) -> bool {
        alike_in(&Document::new(200.0, 100.0), drawn, appearance, (room, &mut EffectWork::new(0, 0)))
    }

    /// [`alike`] in `doc`, with what is left for brush art and for geometry effects.
    fn alike_in(doc: &Document, drawn: &Node, appearance: &Appearance, left: (&mut usize, &mut EffectWork)) -> bool {
        let brushes = [ribbon()];
        draws_as_look(doc, &|name| brushes.iter().find(|b| b.name == name), &text(), appearance, drawn, NodeId(999), left)
    }

    /// The effects in the tiles of a pattern on brushed type count for each drawing, and with an anchor
    /// less left than they make, the type doesn't draw as its look.
    #[test]
    fn effects_in_the_tiles_of_brushed_type_count() {
        let params = serde_json::json!({"moveH": 5.0, "copies": 1});
        let black = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
        let effects = vec![Effect { id: "distort.transform".into(), params, visible: true }];
        let copied = Appearance { items: vec![black], effects, ..Default::default() };
        let tile = Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), copied);
        let mut doc = Document::new(200.0, 100.0);
        doc.patterns.push(vectorcraft_doc::PatternDef::new("Tiled", vec![Arc::new(tile)]));
        let mut brushed = ribbons(1.0, 1);
        brushed.items.insert(0, AppearanceItem::Fill(FillLayer::new(Paint::Pattern { pattern: "Tiled".into(), xf: Default::default() })));
        let drawn = look(&brushed);
        let left = |anchors: usize| {
            let mut work = EffectWork::new(anchors, 1_000_000);
            (alike_in(&doc, &drawn, &brushed, (&mut { MAX_BRUSHED_ART }, &mut work)), work.anchors())
        };
        // The tile's 4 anchors and twice as many, for the type and for its look. Weighing the stroke
        // draws the type twice more.
        let once = 2 * (4 + 8);
        assert_eq!(left(3 * once), (true, 0));
        assert!(!left(3 * once - 1).0);
        // The type and the tile's own 4 anchors for its look fit, and the copies there don't.
        assert_eq!(left(once - 1), (false, 7));
    }

    /// Type draws as a look with the same brush art, and not as one with art twice as wide, one with a
    /// plain stroke, or with a brush there isn't.
    #[test]
    fn brushed_type_draws_as_its_look_alone() {
        let brushed = ribbons(1.0, 1);
        let mut plain = brushed.clone();
        plain.items.iter_mut().for_each(|i| {
            if let AppearanceItem::Stroke(s) = i {
                s.brush = None;
            }
        });
        for (drawn, same) in [(&brushed, true), (&ribbons(2.0, 1), false), (&plain, false)] {
            assert_eq!(alike(&look(drawn), &brushed, &mut { MAX_BRUSHED_ART }), same);
        }
        let none = |_: &str| None;
        let left = (&mut { MAX_BRUSHED_ART }, &mut EffectWork::new(0, 0));
        assert!(!draws_as_look(&Document::new(1.0, 1.0), &none, &text(), &brushed, &look(&brushed), NodeId(999), left));
    }

    /// The brush art comes off the room before anything is compared, for each comparison of each
    /// stroke, and type whose art takes all that is left isn't compared.
    #[test]
    fn brush_art_is_counted_before_it_is_drawn() {
        let one = ribbons(1.0, 1);
        let drawn = look(&one);
        let mut room = MAX_BRUSHED_ART;
        assert!(alike(&drawn, &one, &mut room));
        let taken = MAX_BRUSHED_ART - room;
        // At least an object with 4 anchors for each of the 2 letters.
        assert!(taken >= 10, "{taken}");
        BRUSH_CHECKS_MADE.set(0);
        let mut room = taken;
        assert!(!alike(&drawn, &one, &mut room));
        assert_eq!((room, BRUSH_CHECKS_MADE.get()), (0, 0));
        assert!(!alike(&drawn, &one, &mut room), "nothing is left");
        let mut room = taken + 1;
        assert!(alike(&drawn, &one, &mut room));
        assert_eq!((room, BRUSH_CHECKS_MADE.get()), (1, 1));
        // A red stroke over a wider blue one: two comparisons, each of which draws both.
        let mut wide = ribbons(3.0, 1);
        *wide.items[0].paint_mut() = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let mut room = MAX_BRUSHED_ART;
        assert!(alike(&look(&wide), &wide, &mut room));
        let wider = MAX_BRUSHED_ART - room;
        let two = Appearance { items: [wide.items, one.items].concat(), ..Default::default() };
        BRUSH_CHECKS_MADE.set(0);
        let mut room = MAX_BRUSHED_ART;
        assert!(alike(&look(&two), &two, &mut room));
        assert_eq!((MAX_BRUSHED_ART - room, BRUSH_CHECKS_MADE.get()), (2 * (taken + wider), 2));
    }

    /// Art under 2 pixels across where it is compared isn't compared: it takes no room.
    #[test]
    fn art_too_thin_to_compare_takes_no_room() {
        let thin = ribbons(0.02, 1);
        let mut room = MAX_BRUSHED_ART;
        assert!(!alike(&look(&thin), &thin, &mut room));
        assert_eq!(room, MAX_BRUSHED_ART);
    }

    /// A width profile that widens thin art has it compared only where the brush follows the profile.
    #[test]
    fn thin_art_is_widened_only_by_a_profile_its_brush_follows() {
        // GUARDS: a profile the brush doesn't follow counted, so art too thin to tell apart was compared.
        for follows in [false, true] {
            let mut thin = ribbons(0.02, 1);
            let AppearanceItem::Stroke(s) = &mut thin.items[0] else { panic!("a stroke") };
            s.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 100.0, 100.0), (1.0, 100.0, 100.0)] });
            s.brush_uses_width_profile = follows;
            let mut room = MAX_BRUSHED_ART;
            let same = alike(&look(&thin), &thin, &mut room);
            assert_eq!(room < MAX_BRUSHED_ART, follows, "the brush follows the profile: {follows}");
            assert!(follows || !same, "too thin to compare");
        }
    }

    /// Art that a stroke's own settings for its brush draw thinner or wider is compared by the width
    /// they give it.
    #[test]
    fn a_strokes_own_brush_settings_say_how_wide_its_art_is() {
        // GUARDS: the brush's own width counted, so art too thin to tell apart was compared.
        for (width, own, compared) in [(0.1, None, true), (0.1, Some(10.0), false), (0.02, None, false), (0.02, Some(1000.0), true)] {
            let mut ap = ribbons(width, 1);
            let AppearanceItem::Stroke(s) = &mut ap.items[0] else { panic!("a stroke") };
            s.brush_options.extend(own.map(|own: f64| ("width".to_string(), serde_json::json!(own))));
            let mut room = MAX_BRUSHED_ART;
            alike(&look(&ap), &ap, &mut room);
            assert_eq!(room < MAX_BRUSHED_ART, compared, "{width} points, {own:?}%");
        }
    }

    /// `frames` on the layer of a document with the brush "Ribbon", in one thread when there are
    /// several, each over a look (`looks`) and waiting to take one point strokes of that brush.
    fn waiting(frames: &[TextObject], looks: &[Node]) -> (Document, WarpedType, Vec<NodeId>) {
        let mut doc = Document::new(400.0, 100.0);
        vectorcraft_brush::store(&mut doc, &[ribbon()]);
        let layer = doc.layers[0].id;
        let (mut ids, mut dashed) = (vec![], vec![]);
        for (frame, look) in frames.iter().zip(looks) {
            let mut look = look.clone();
            look.id = doc.alloc_id();
            for piece in look.children_mut().unwrap() {
                Arc::make_mut(piece).id = doc.alloc_id();
            }
            let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(frame.clone())));
            let mut styled = Node::group(text.id, vec![]);
            styled.appearance = ribbons(1.0, 1).into();
            dashed.push(DashedLook {
                slot: text.id,
                look: Some(look.id),
                characters: false,
                style: String::new(),
                styled: Arc::new(styled),
                brushed: 1,
            });
            ids.push(text.id);
            doc.insert(Some(layer), usize::MAX, look).unwrap();
            doc.insert(Some(layer), usize::MAX, text).unwrap();
        }
        if ids.len() > 1 {
            doc.text_threads.push(ids.clone());
        }
        // Type with an Art brush takes none of the checks of aligned dashes.
        (doc, WarpedType { dashed, dash_checks: 0, ..Default::default() }, ids)
    }

    /// The type of `ids` that opens live once it is settled. Only the looks it takes the place of go.
    fn settled((mut doc, mut warped, ids): (Document, WarpedType, Vec<NodeId>)) -> Vec<NodeId> {
        let threaded = doc.text_threads.iter().flatten().copied().collect();
        let live = warped.settle_dashed(&mut doc, &mut [], Some, &HashMap::new(), &threaded, &mut vec![]).live;
        for id in &ids {
            assert_eq!(doc.node(*id).unwrap().appearance.items.len(), usize::from(live.contains(id)));
        }
        assert_eq!(doc.layers[0].children().unwrap().len(), 2 * ids.len() - live.len());
        live
    }

    fn text_of(n: Node) -> TextObject {
        let NodeKind::Text(t) = n.kind else { panic!("type: {n:?}") };
        *t
    }

    /// Type with an Art brush takes the place of a look it draws as, and stays over one that draws
    /// wider brush art.
    #[test]
    fn type_with_an_art_brush_takes_the_place_of_a_look_it_draws_as() {
        for (drawn, same) in [(1.0, true), (2.0, false)] {
            let one = waiting(&[text_of(text())], &[look(&ribbons(drawn, 1))]);
            let ids = one.2.clone();
            assert_eq!(settled(one), if same { ids } else { vec![] }, "{drawn}");
        }
    }

    /// A frame of a thread is compared with the part of the story it shows, though the first frame
    /// holds all of it.
    #[test]
    fn a_threaded_frame_is_compared_with_the_part_of_the_story_it_shows() {
        let frame = |x: f64, text: &str| {
            let mut t = TextObject::point(Point::ZERO, text, CharStyle { size: 20.0, ..Default::default() });
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(x, 10.0, x + 100.0, 42.0)) };
            t.xf = kurbo::Affine::IDENTITY;
            t
        };
        let frames = [frame(10.0, "One\nTwo"), frame(150.0, "")];
        let drawn = |t: TextObject| {
            let mut n = Node::new(NodeId(5), NodeKind::Text(Box::new(t)));
            n.appearance = ribbons(1.0, 1).into();
            vectorcraft_effects::outline_text(&n).unwrap()
        };
        let own = waiting(&frames, &[drawn(frame(10.0, "One")), drawn(frame(150.0, "Two"))]);
        let ids = own.2.clone();
        assert_eq!(settled(own), ids);
        // The first look draws the first line of the story, and the second draws it too.
        let same = waiting(&frames, &[drawn(frame(10.0, "One")), drawn(frame(150.0, "One"))]);
        let first = same.2[0];
        assert_eq!(settled(same), [first]);
    }

    /// Type whose look was empty takes its brush only when it shows nothing.
    #[test]
    fn type_over_an_empty_look_takes_its_brush_when_it_shows_nothing() {
        for (words, takes) in [("", true), ("HI", false)] {
            let style = CharStyle { size: 40.0, ..Default::default() };
            let t = TextObject::point(Point::new(20.0, 60.0), words, style);
            let (mut doc, mut warped, ids) = waiting(&[t], &[look(&ribbons(1.0, 1))]);
            doc.remove(warped.dashed[0].look.take().unwrap()).unwrap();
            let live = warped.settle_dashed(&mut doc, &mut [], Some, &HashMap::new(), &BTreeSet::new(), &mut vec![]).live;
            assert_eq!(live, if takes { ids.clone() } else { vec![] }, "{words:?}");
            assert_eq!(doc.node(ids[0]).unwrap().appearance.items.len(), usize::from(takes), "{words:?}");
        }
    }

    /// The story of a thread counts once for each frame and once more, however little it holds, and a
    /// thread past the limit isn't laid out.
    #[test]
    fn the_text_laid_out_through_threads_is_counted() {
        let frame = |text: &str| TextObject::point(Point::ZERO, text, CharStyle::default());
        let (story, empty) = (frame("One story"), frame(""));
        assert_eq!(flow_left(30, &[&story, &empty]), Some(3));
        assert_eq!(flow_left(26, &[&story, &empty]), None);
        assert_eq!(flow_left(3, &[&empty, &empty]), Some(0));
        let long = "a".repeat(MAX_FLOWED_TEXT / 3 + 1);
        let area = |text: &str| {
            let mut t = frame(text);
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 20.0)) };
            t
        };
        let looks = [look(&ribbons(1.0, 1)), look(&ribbons(1.0, 1))];
        let (doc, _, ids) = waiting(&[area(&long), area("")], &looks);
        assert_eq!(flowed_frames(&doc, &ids.into_iter().collect()).len(), 0);
    }

    /// Only the strokes that show with an Art brush are found, and none beside effects that show or
    /// dashes aligned to corners.
    #[test]
    fn strokes_with_an_art_brush_are_found_by_place() {
        let is_art = |name: &str| name == "Ribbon";
        let edited = |edit: &dyn Fn(&mut StrokeLayer)| {
            let mut ap = ribbons(1.0, 2);
            if let Some(AppearanceItem::Stroke(s)) = ap.items.first_mut() {
                edit(s);
            }
            art_strokes(&ap, is_art)
        };
        let blur = |visible| Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 2.0}), visible };
        assert_eq!(edited(&|_| ()), Some(vec![0, 1]));
        assert_eq!(edited(&|s| s.visible = false), Some(vec![1]));
        // GUARDS: a stroke at 0% opacity was weighed, which nothing it draws could pass.
        assert_eq!(edited(&|s| s.opacity = 0.0), Some(vec![1]));
        assert_eq!(edited(&|s| s.width = 0.0), Some(vec![1]));
        assert_eq!(edited(&|s| s.paint = Paint::None), Some(vec![1]));
        assert_eq!(edited(&|s| s.brush = Some("Nib".into())), Some(vec![1]));
        assert_eq!(edited(&|s| s.effects.push(blur(false))), Some(vec![0, 1]));
        assert_eq!(edited(&|s| s.effects.push(blur(true))), None);
        assert_eq!(edited(&|s| s.dash = Some(Dash { pattern: vec![6.0, 4.0], offset: 0.0, align_corners: true })), None);
        let effect = Appearance { effects: vec![blur(true)], ..ribbons(1.0, 1) };
        assert_eq!(art_strokes(&effect, is_art), None);
        assert_eq!(art_strokes(&effect, |_| false), Some(vec![]), "no stroke with an Art brush");
    }
}
