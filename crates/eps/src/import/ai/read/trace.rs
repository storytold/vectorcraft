//! Image Trace objects: a group on `%_` lines holding the source image, whose dictionary has the
//! tracing's options in `<prefix>options`; the drawn tracing, a group on plain lines, whose
//! dictionary has its counts in `<prefix>statistics` (`pathcount`, `anchorcount`, `colorcount`);
//! then the plug-in's `(name) … XP`, and the tracing's own name and transparency. The file doesn't
//! draw the source image.
//!
//! The options read, each a key after `<prefix>`:
//!
//! - `visualize`: the view. 0 is the tracing result, the only one whose drawn art is the tracing
//!   as it is: another view draws the outlines or the source image instead.
//! - `mode`: 0 color, 1 grays, 2 black and white, with `ip/threshold`.
//! - `ip/typecolor`: 0 automatic (`ip/AutomaticcolorsFidelity`), 1 limited (`ip/Limitedcolors`),
//!   2 full tone (`ip/FullcolorsFidelity`); `ip/grayscale`, the number of grays; `ip/LibraryName`
//!   and `ip/ColorGroupName`, the swatches used instead (`NoLib` for none, `All` for every group).
//! - `ip/PathFidelity`, `ip/CornerFidelity`, `ip/NoiseFidelity`; `ip/OverlappingOrAbutting`:
//!   0 abutting, 1 overlapping.
//! - `tracing/fills`, `tracing/strokes`, `tracing/maxstrokeweight`.
//! - `output/snapcurvestolines`, `output/ignorewhite`, `output/shouldIgnoreColors` with the
//!   16-bit RGB colors of `output/ignoreColors`; `in/autogrouping`, `in/fitliveshapes` and
//!   `ip/enableGradient`.
//!
//! The tracing opens as an Image Trace object of the source image and the art as drawn: nothing is
//! traced again until its settings change. One in another view, or with options
//! [`TraceParams`] can't hold, stays a group of its drawn art, its source image hidden.

use vectorcraft_doc::{TRACE_NAME, TraceMade, TraceView};
use vectorcraft_trace::{Method, Mode, Palette, TraceParams};

use super::legacy_object::last_kept;
use super::obj::Names;
use super::{Affine, Arc, BlendMode, HashSet, Knockout, Node, NodeId, NodeKind, Obj, Reader, Rect, V};

/// The plug-in that writes Image Trace objects.
pub(super) const PLUGIN: &str = "Adobe Vectorized Object"; // brand-ok: the plug-in name the files use
/// What the keys of an Image Trace object's dictionaries start with.
const PREFIX: &str = "adobe/vectorize/"; // brand-ok: the keys' names in the files
/// The note for an Image Trace object that keeps its drawn art.
pub(super) const DRAWN: &str =
    "an Image Trace object VectorCraft couldn't read as a live tracing comes in as its drawn art, with its source image hidden";

/// An Image Trace object whose source image was read last, waiting for its drawn art and its `XP`.
#[derive(Debug)]
pub(super) struct PendingTrace {
    /// The group holding the source image.
    source: NodeId,
    /// `None` when the object can't be a live tracing.
    params: Option<TraceParams>,
    /// The drawn art's paths, anchors and colors.
    counts: Option<[u64; 3]>,
}

/// The first number of entry `key` of `o`, or `default` without the entry; `None` when it isn't
/// a number from `least` to `most`.
fn number(o: &Obj, key: &str, (least, most): (f64, f64), default: f64) -> Option<f64> {
    let key = format!("{PREFIX}{key}");
    if o.get(&key).is_none() {
        return Some(default);
    }
    o.nums(&key).first().copied().filter(|v| (least..=most).contains(v))
}

/// [`number`], a whole one.
fn whole(o: &Obj, key: &str, range: (f64, f64), default: u32) -> Option<u32> {
    number(o, key, range, f64::from(default)).filter(|v| v.fract() == 0.0).map(|v| v as u32)
}

/// The on or off entry `key` of `o`, or `default` without it.
fn flag(o: &Obj, key: &str, default: bool) -> Option<bool> {
    whole(o, key, (0.0, 1.0), u32::from(default)).map(|v| v == 1)
}

/// The tracing settings of the options `o`; `None` for another view, or options
/// [`TraceParams`] can't hold. `names` reads the color group's name as it reads the palette's.
fn params(o: &Obj, names: &Names) -> Option<TraceParams> {
    let mut p = TraceParams::default();
    if whole(o, "visualize", (0.0, 4.0), 0)? != 0 {
        return None;
    }
    // Without its mode, the rest says too little.
    o.get(&format!("{PREFIX}mode"))?;
    match whole(o, "mode", (0.0, 2.0), 0)? {
        0 => {
            p.mode = Mode::Color;
            colors(o, names, &mut p)?;
        }
        1 => {
            p.mode = Mode::Grayscale;
            // A tracing here has at least two colors or grays.
            p.colors = whole(o, "ip/grayscale", (0.0, 256.0), p.colors)?.max(2);
        }
        _ => {
            p.mode = Mode::BlackAndWhite;
            p.threshold = u8::try_from(whole(o, "ip/threshold", (0.0, 255.0), u32::from(p.threshold))?).ok()?;
        }
    }
    p.paths = number(o, "ip/PathFidelity", (0.0, 100.0), p.paths)?;
    p.corners = number(o, "ip/CornerFidelity", (0.0, 100.0), p.corners)?;
    p.noise = whole(o, "ip/NoiseFidelity", (0.0, 10_000.0), p.noise)?;
    p.method = if flag(o, "ip/OverlappingOrAbutting", false)? { Method::Overlapping } else { Method::Abutting };
    p.fills = flag(o, "tracing/fills", p.fills)?;
    p.strokes = flag(o, "tracing/strokes", p.strokes)?;
    if !p.fills && !p.strokes {
        return None;
    }
    p.stroke_width = number(o, "tracing/maxstrokeweight", (0.0, 10_000.0), p.stroke_width).filter(|w| *w > 0.0)?;
    p.snap_curves_to_lines = flag(o, "output/snapcurvestolines", p.snap_curves_to_lines)?;
    p.auto_grouping = flag(o, "in/autogrouping", p.auto_grouping)?;
    p.shapes = flag(o, "in/fitliveshapes", p.shapes)?;
    p.gradients = flag(o, "ip/enableGradient", p.gradients)?;
    (p.ignore_white, p.ignore_color) = ignored(o)?;
    Some(p)
}

/// Where Color mode's colors come from.
fn colors(o: &Obj, names: &Names, p: &mut TraceParams) -> Option<()> {
    let limit = whole(o, "ip/Limitedcolors", (0.0, 256.0), p.colors)?.max(2);
    match o.text(&format!("{PREFIX}ip/LibraryName")).as_deref() {
        None | Some("" | "NoLib") => match whole(o, "ip/typecolor", (0.0, 2.0), 1)? {
            0 => {
                p.palette = Palette::Automatic;
                p.color_detail = number(o, "ip/AutomaticcolorsFidelity", (0.0, 100.0), p.color_detail)?;
            }
            1 => (p.palette, p.colors) = (Palette::Limited, limit),
            _ => {
                p.palette = Palette::FullTone;
                p.color_detail = number(o, "ip/FullcolorsFidelity", (0.0, 100.0), p.color_detail)?;
            }
        },
        // The document's swatches, those of one color group when it names one.
        Some("Document Library") => {
            (p.palette, p.colors) = (Palette::DocumentLibrary, limit);
            // The palette, where the group is defined, has the note on a name that isn't UTF-8.
            let group = o.get(&format!("{PREFIX}ip/ColorGroupName")).into_iter().flatten().find_map(|v| match v {
                V::Str(bytes) => Some(names.quiet(bytes)),
                _ => None,
            });
            p.color_group = group.filter(|g| !g.is_empty() && g != "All");
        }
        // The swatches of a library this document may not have.
        Some(_) => return None,
    }
    Some(())
}

/// Ignore Color: whether it is on, and its color when that isn't white; `None` when it is on
/// without exactly one color, the number [`TraceParams`] holds.
fn ignored(o: &Obj) -> Option<(bool, Option<String>)> {
    let white = flag(o, "output/ignorewhite", false)?;
    // Files without `shouldIgnoreColors` ignore white only.
    if !flag(o, "output/shouldIgnoreColors", false)? {
        return Some((white, None));
    }
    let mut items = o.obj(&format!("{PREFIX}output/ignoreColors"))?.items();
    let (Some(color), None) = (items.next(), items.next()) else { return None };
    // An array's last value may have no `,` after it, which leaves it in the content.
    let mut channels = color.entries.iter().flat_map(|(_, v)| v).chain(&color.content).filter_map(V::num);
    let (Some(r), Some(g), Some(b), None) = (channels.next(), channels.next(), channels.next(), channels.next()) else { return None };
    if ![r, g, b].iter().all(|v| (0.0..=65_535.0).contains(v)) {
        return None;
    }
    let [r, g, b] = [r, g, b].map(|v| (v / 257.0).round() as u8);
    // White and another color are two.
    if white && [r, g, b] != [255; 3] {
        return None;
    }
    Some((true, ([r, g, b] != [255; 3]).then(|| format!("#{r:02x}{g:02x}{b:02x}"))))
}

/// The paths, anchors and colors of the statistics `o`, when it has all three.
fn counts(o: &Obj) -> Option<[u64; 3]> {
    let count = |key: &str| {
        let n = o.nums(&format!("{PREFIX}statistics/{key}")).first().copied()?;
        (n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&n)).then_some(n as u64)
    };
    Some([count("pathcount")?, count("anchorcount")?, count("colorcount")?])
}

/// Does `n` only hold its members, with no name, state or look of its own?
fn plain_group(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { clip: false, .. })
        && (n.visible, n.locked, n.opacity, n.blend, n.isolate) == (true, false, 1.0, BlendMode::Normal, false)
        && (n.knockout, n.knockout_shape) == (Knockout::Neutral, false)
        && n.name.is_none()
        && n.appearance.items.is_empty()
        && n.appearance.effects.is_empty()
        && *n.extras() == Default::default()
}

/// A placed file's pixels have two places they may be at (`elsewhere`, see
/// [`super::Structure::placed_elsewhere`]), which the page tells apart where it draws them. The
/// `image` of a tracing isn't drawn: it goes where more of the drawn tracing (`traced`, its
/// bounds) is in it. Where both hold as much, it stays one of those the page tells apart.
fn place_source(elsewhere: &mut Vec<(NodeId, Affine)>, image: &mut Node, traced: Rect) {
    let Some(entry) = elsewhere.iter().rposition(|(id, _)| *id == image.id) else { return };
    let (Some((_, shift)), NodeKind::Image(im)) = (elsewhere.get(entry).copied(), &mut image.kind) else { return };
    let pixels = Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height));
    let inside = |xf: Affine| xf.transform_rect_bbox(pixels).intersect(traced).area();
    let (here, there) = (inside(im.xf), inside(im.xf * shift));
    if there > here {
        im.xf *= shift;
    }
    if there != here {
        elsewhere.remove(entry);
    }
}

/// The name of `object` for the drawn look that stands for it. The look of a live tracing isn't
/// one: it takes the file's name for the tracing (`kept`), not the one that makes it a tracing.
pub(super) fn look_name(object: &Node, kept: &mut Option<(NodeId, String)>) -> Option<String> {
    if object.extras().trace.is_none() {
        return object.name.clone();
    }
    kept.take_if(|(id, _)| *id == object.id).map(|(_, name)| name)
}

impl Reader<'_> {
    /// The parts of an Image Trace object in the last object's dictionary `o`: the options of a
    /// source image on `%_` lines, which is hidden as the file doesn't draw it, or the counts of
    /// the drawn art.
    pub(super) fn trace_dictionary(&mut self, o: &Obj) {
        if let Some(options) = o.obj(&format!("{PREFIX}options")) {
            let Some(id) = self.last_object().map(|n| n.id).filter(|id| self.hidden_ids.contains(id)) else { return };
            let Some(source) = self.last_object().filter(|n| matches!(n.kind, NodeKind::Group { clip: false, .. })) else { return };
            source.visible = false;
            // A source that is a page of a file or an included EPS file becomes a placed document
            // after reading: a live tracing's is an image. A linked one whose pixels aren't in the
            // data is a placeholder, which a new trace would put in place of the drawn art.
            let image = source.children().and_then(|c| c.last()).map_or(id, |n| n.id);
            let pages = self.placed_pages.iter().rev().map(|p| p.id).take_while(|p| *p >= image);
            let eps = self.placed_eps.iter().rev().map(|p| p.id).take_while(|p| *p >= image);
            let links = self.placeholder_images.iter().rev().copied().take_while(|p| *p >= image);
            let no_pixels = pages.chain(eps).chain(links).any(|p| p == image);
            let params = params(options, &self.names).filter(|_| !no_pixels);
            if self.trace.replace(PendingTrace { source: id, params, counts: None }).is_some() {
                self.warn(DRAWN);
            }
        } else if let Some(statistics) = o.obj(&format!("{PREFIX}statistics"))
            && let Some(trace) = &mut self.trace
        {
            trace.counts = counts(statistics);
        }
    }

    /// The `XP` of an Image Trace object: the source image waiting in this container and the art
    /// drawn after it become one Image Trace object, or, where they can't, the drawn art stays.
    pub(super) fn end_trace(&mut self) {
        let Some(trace) = self.trace.take() else { return };
        let parts = self.frames.last().and_then(|f| {
            let before = |end: usize| f.children.get(..end).and_then(|c| last_kept(c, &self.legacy_left_out));
            let drawn_at = before(f.children.len())?;
            let at = before(drawn_at)?;
            let (source, drawn) = (f.children.get(at)?, f.children.get(drawn_at)?);
            (source.id == trace.source).then_some((at, drawn_at, source, drawn))
        });
        let Some((at, drawn_at, source, drawn)) = parts else {
            self.warn(DRAWN);
            return;
        };
        let image = match source.children().map(|c| c.as_slice()) {
            Some([image]) if matches!(image.kind, NodeKind::Image(_)) => Some(image.as_ref().clone()),
            _ => None,
        };
        // Objects the reader couldn't read come in as the page's art in their place, which the
        // tracing didn't make. Ids are given out in reading order: only those from the source's
        // first on can be the tracing's.
        let first = image.as_ref().map_or(source.id, |i| i.id.min(source.id));
        let left: HashSet<NodeId> = self.unread.iter().rev().map(|(id, _)| *id).take_while(|id| *id >= first).collect();
        let mut unread = false;
        if !left.is_empty() {
            for part in [source, drawn] {
                part.walk(&mut |n| unread |= left.contains(&n.id));
            }
        }
        // The name and state after the `XP` are the tracing's, live or not.
        self.after_object = true;
        let settings = trace.params.and_then(|p| serde_json::to_value(p).ok());
        let (Some(mut image), Some(settings), false, true) = (image, settings, unread, matches!(drawn.kind, NodeKind::Group { clip: false, .. }))
        else {
            self.warn(DRAWN);
            return;
        };
        if let Some(traced) = drawn.geometric_bounds() {
            place_source(&mut self.placed_elsewhere, &mut image, traced);
        }
        self.hidden_ids.remove(&trace.source);
        self.hidden_ids.remove(&image.id);
        image.visible = false;
        let Some(f) = self.frames.last_mut() else { return };
        let Some(group) = f.children.get_mut(drawn_at) else { return };
        if let Some(children) = group.children_mut() {
            // The drawn group holds the traced paths in a group of their own.
            if let [only] = children.as_slice()
                && plain_group(only)
                && let Some(paths) = only.children().cloned()
            {
                *children = paths;
            }
            children.insert(0, Arc::new(image));
        }
        let mut made = vec![];
        group.walk(&mut |n| made.push(n.id));
        let id = group.id;
        group.name = Some(TRACE_NAME.into());
        let mut record = serde_json::json!({ "preset": "Custom", "params": settings, "view": TraceView::Result.id() });
        if let (Some([paths, anchors, colors]), Some(record)) = (trace.counts, record.as_object_mut()) {
            record.insert("info".into(), serde_json::json!({ "paths": paths, "anchors": anchors, "colors": colors }));
        }
        group.extras_mut().trace = Some(Box::new(record));
        group.set_trace_made(&TraceMade::of(made.into_iter().filter(|n| *n != id)));
        f.children.remove(at);
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_testkit::ai;

    use super::*;

    /// An embedded 2 × 2 image on `%_` lines, 20 pt wide, its lower left corner at 20 40.
    const IMAGE: &str = "%_%AI5_File:\n%_%AI5_BeginRaster\n%_() 1 XG\n%_/DeviceRGB XN\n%_[ 10 0 0 10 20 60 ] 2 2 0 Xh\n\
         %_[ 10 0 0 10 20 60 ] 0 0 2 2 2 2 8 3 0 0 1 0 4 4 0 0\n%_%%BeginData: 15\nXI\nABCDEFGHIJKL%_%%EndData\n%_XH\n%_%AI5_EndRaster\n%_N\n";
    const RESULT: (&str, &str) = ("visualize", "0 /Int");
    const SIX_COLORS: [(&str, &str); 4] = [RESULT, ("mode", "0 /Int"), ("ip/typecolor", "1 /Int"), ("ip/Limitedcolors", "6 /Int")];

    /// The source image with the tracing options `options`, in a group on `%_` lines.
    fn source(options: &[(&str, &str)]) -> String {
        let options: String = options.iter().map(|(k, v)| format!("%_{v} ({PREFIX}{k}) ,\n")).collect();
        format!("%_0 Ae\n%_u\n{IMAGE}%_U\n%_/ArtDictionary :\n%_/Dictionary :\n{options}%_; ({PREFIX}options) ,\n%_;\n%_9 () XW\n")
    }

    /// The drawn tracing: a red and a blue bar, in a group with the state `state`.
    fn drawn(state: &str) -> String {
        let (red, blue) = (ai::rect(20.0, 40.0, 30.0, 60.0), ai::rect(30.0, 40.0, 40.0, 60.0));
        let counts: String = [("pathcount", 2), ("anchorcount", 8), ("colorcount", 3)]
            .iter()
            .map(|(k, n)| format!("%_{n} /Int ({PREFIX}statistics/{k}) ,\n"))
            .collect();
        format!(
            "0 Ae\nu\nu\n0 0 0 0 1 0 0 Xa\n{red}f\n0 0 0 0 0 0 1 Xa\n{blue}f\nU\n{state}6 () XW\nU\n\
             %_/ArtDictionary :\n%_/Dictionary : /NotRecorded ,\n{counts}%_; ({PREFIX}statistics) ,\n%_;\n9 () XW\n0 Ae\n"
        )
    }

    /// The plug-in's end, then the tracing's own name and transparency.
    fn end() -> String {
        format!("({PLUGIN}) 1 0 0 XP\n{}1 0.4 0 2 0 Xy\n0 0 Xd\n6 () XW\n", ai::named("Badge"))
    }

    fn read(art: &str) -> (Vec<Arc<Node>>, Vec<String>) {
        let data = ai::editing_data(200.0, 100.0, &ai::layer("Art", art));
        let s = crate::import::ai::read(data.as_bytes(), true).unwrap();
        (s.doc.layers[0].children().unwrap().clone(), s.warnings)
    }

    /// The settings of the tracing with `options`, or `None` when it isn't live.
    fn settings(options: &[(&str, &str)]) -> Option<TraceParams> {
        let (art, _) = read(&(source(options) + &drawn("") + &end()));
        let trace = art.last().unwrap().extras().trace.clone()?;
        Some(serde_json::from_value(trace["params"].clone()).unwrap())
    }

    #[test]
    fn an_image_trace_object_opens_live_with_its_source_image_and_drawn_art() {
        let (art, warnings) = read(&(source(&SIX_COLORS) + &drawn("") + &end()));
        let [trace] = art.as_slice() else { panic!("one object: {art:#?}") };
        assert_eq!((trace.name.as_deref(), trace.visible, trace.opacity, trace.blend), (Some(TRACE_NAME), true, 0.4, BlendMode::Multiply));
        let children = trace.children().unwrap();
        let [image, red, blue] = children.as_slice() else { panic!("the image and two paths: {children:#?}") };
        assert!(matches!(image.kind, NodeKind::Image(_)) && !image.visible, "{image:#?}");
        for path in [red, blue] {
            assert!(matches!(path.kind, NodeKind::Path { .. }) && path.visible, "{path:#?}");
        }
        let (from, to) = (image.geometric_bounds().unwrap(), trace.geometric_bounds().unwrap());
        assert!((from.center() - to.center()).hypot() < 1e-6, "the image lies under its tracing: {from:?} {to:?}");
        let made = trace.trace_made().unwrap();
        assert_eq!([image.id, red.id, blue.id, trace.id].map(|id| made.contains(id)), [true, true, true, false]);
        let record = trace.extras().trace.clone().unwrap();
        assert_eq!(record["info"], serde_json::json!({"paths": 2, "anchors": 8, "colors": 3}));
        let params: TraceParams = serde_json::from_value(record["params"].clone()).unwrap();
        assert_eq!((params.mode, params.palette, params.colors), (Mode::Color, Palette::Limited, 6));
        assert!(!warnings.iter().any(|w| w == DRAWN), "{warnings:?}");
    }

    #[test]
    fn a_traced_group_with_transparency_of_its_own_stays_a_group() {
        let (art, _) = read(&(source(&SIX_COLORS) + &drawn("0 0.5 0 2 0 Xy\n0 0 Xd\n") + &end()));
        let children = art[0].children().unwrap();
        assert!(art[0].extras().trace.is_some());
        assert_eq!(children.len(), 2);
        assert_eq!((children[1].children().map(Vec::len), children[1].opacity), (Some(2), 0.5));
        // Knockout Group alone, too.
        let (art, _) = read(&(source(&SIX_COLORS) + &drawn("0 1 0 1 0 Xy\n0 0 Xd\n") + &end()));
        let children = art[0].children().unwrap();
        assert_eq!((children.len(), children[1].knockout), (2, Knockout::On));
    }

    #[test]
    fn a_hidden_and_locked_tracing_opens_live_hidden_and_locked() {
        let state = drawn("").replacen("0 Ae\nu\n", "0 Ae\n1 Xw\n1 A\nu\n0 Xw\n0 A\n", 1);
        let (art, _) = read(&(source(&SIX_COLORS) + &state + &end()));
        assert_eq!((art.len(), art[0].visible, art[0].locked, art[0].extras().trace.is_some()), (1, false, true, true));
    }

    /// The drawn look of a tracing with a graphic style the reader doesn't have stands for it,
    /// under the file's name for the tracing: it isn't an Image Trace object.
    #[test]
    fn the_look_of_a_styled_tracing_takes_the_files_name() {
        let own: String = (drawn("") + &format!("({PLUGIN}) 1 0 0 XP\n") + &ai::named("Badge"))
            .lines()
            .map(|l| if l.starts_with("%_") { format!("{l}\n") } else { format!("%_{l}\n") })
            .collect();
        let look = format!("0 Ae\nu\n0 0 0 0 1 0 0 Xa\n{}f\nU\n0 0 Xd\n6 () XW\n", ai::rect(20.0, 40.0, 40.0, 60.0));
        let (art, warnings) = read(&(look + &source(&SIX_COLORS) + &own + "1 (Gone style) XW\n"));
        let [look] = art.as_slice() else { panic!("one object: {art:#?} {warnings:?}") };
        assert_eq!((look.name.as_deref(), look.children().map(Vec::len)), (Some("Badge"), Some(1)));
        assert!(look.extras().trace.is_none());
    }

    #[test]
    fn the_options_become_the_tracings_settings() {
        let bw = [
            RESULT,
            ("mode", "2 /Int"),
            ("ip/threshold", "90 /Int"),
            ("ip/PathFidelity", "40 /Real"),
            ("ip/CornerFidelity", "80 /Real"),
            ("ip/NoiseFidelity", "12 /Int"),
            ("ip/OverlappingOrAbutting", "1 /Int"),
            ("tracing/fills", "0 /Bool"),
            ("tracing/strokes", "1 /Bool"),
            ("tracing/maxstrokeweight", "7.5 /Real"),
            ("output/snapcurvestolines", "1 /Bool"),
            ("output/ignorewhite", "1 /Bool"),
            ("in/autogrouping", "1 /Bool"),
            ("in/fitliveshapes", "1 /Bool"),
        ];
        let want = TraceParams {
            mode: Mode::BlackAndWhite,
            threshold: 90,
            paths: 40.0,
            corners: 80.0,
            noise: 12,
            method: Method::Overlapping,
            fills: false,
            strokes: true,
            stroke_width: 7.5,
            snap_curves_to_lines: true,
            ignore_white: true,
            auto_grouping: true,
            shapes: true,
            ..TraceParams::default()
        };
        assert_eq!(settings(&bw), Some(want));
        let p = settings(&[RESULT, ("mode", "1 /Int"), ("ip/grayscale", "50 /Int")]).unwrap();
        assert_eq!((p.mode, p.colors), (Mode::Grayscale, 50));

        let color = |more: &[(&str, &str)]| settings(&[&[RESULT, ("mode", "0 /Int")], more].concat()).unwrap();
        let p = color(&[("ip/typecolor", "0 /Int"), ("ip/AutomaticcolorsFidelity", "85 /Real"), ("ip/FullcolorsFidelity", "20 /Real")]);
        assert_eq!((p.palette, p.color_detail), (Palette::Automatic, 85.0));
        let p = color(&[("ip/typecolor", "2 /Int"), ("ip/FullcolorsFidelity", "20 /Real"), ("ip/enableGradient", "1 /Bool")]);
        assert_eq!((p.palette, p.color_detail, p.gradients), (Palette::FullTone, 20.0, true));
        let library = ("ip/LibraryName", "(Document Library) /UnicodeString");
        let p = color(&[library, ("ip/ColorGroupName", "(All) /UnicodeString"), ("ip/Limitedcolors", "5 /Int")]);
        assert_eq!((p.palette, p.colors, p.color_group), (Palette::DocumentLibrary, 5, None));
        let p = color(&[library, ("ip/ColorGroupName", "(Brand) /UnicodeString")]);
        assert_eq!(p.color_group.as_deref(), Some("Brand"));
    }

    /// A tracing's color group has the name the palette gives that group, in the encoding picked for
    /// names that aren't UTF-8.
    #[test]
    fn a_tracings_color_group_is_named_as_in_the_palette_in_a_legacy_encoding() {
        use crate::import::ai::NameEncoding;
        // 色 (color) in Shift_JIS.
        let name = r"\220F";
        let palette = format!("%AI5_BeginPalette\n0 0 Pb\n1 ({name}) 1 Pg\n0 1 1 0 (Red ink) 0 x\n(Red ink)\nPc\nPB\n%AI5_EndPalette\n");
        let group = format!("({name}) /UnicodeString");
        let options = [RESULT, ("mode", "0 /Int"), ("ip/LibraryName", "(Document Library) /UnicodeString"), ("ip/ColorGroupName", group.as_str())];
        let art = ai::layer("Art", &(source(&options) + &drawn("") + &end()));
        let data = ai::editing_data(200.0, 100.0, &(palette + &art));
        for (encoding, want) in [(NameEncoding::ShiftJis, "色"), (NameEncoding::Windows1252, "\u{90}F")] {
            let s = crate::import::ai::read_in(data.as_bytes(), true, encoding).unwrap();
            assert_eq!(s.doc.swatch_groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), [want], "{encoding:?}");
            let trace = s.doc.layers[0].children().unwrap().last().unwrap().extras().trace.clone().unwrap();
            let params: TraceParams = serde_json::from_value(trace["params"].clone()).unwrap();
            assert_eq!((params.palette, params.color_group.as_deref()), (Palette::DocumentLibrary, Some(want)), "{encoding:?}");
            assert_eq!(s.warnings.iter().filter(|w| w.contains("isn't UTF-8")).count(), 1, "one note on the name: {:?}", s.warnings);
        }
    }

    /// The `ignoreColors` array of 16-bit colors.
    fn colors_ignored(colors: &[[u32; 3]]) -> String {
        let colors: String = colors.iter().map(|c| format!("/Array :\n%_{} /Int ,\n%_{} /Int ,\n%_{} /Int ,\n%_; ,\n%_", c[0], c[1], c[2])).collect();
        format!("/Array :\n%_{colors};")
    }

    #[test]
    fn ignore_color_takes_white_or_one_other_color() {
        let ignoring = |colors: &[[u32; 3]]| {
            let list = colors_ignored(colors);
            let p = settings(&[RESULT, ("mode", "2 /Int"), ("output/shouldIgnoreColors", "1 /Bool"), ("output/ignoreColors", list.as_str())])?;
            Some((p.ignore_white, p.ignore_color))
        };
        assert_eq!(ignoring(&[[65_535; 3]]), Some((true, None)));
        assert_eq!(ignoring(&[[65_535, 32_896, 0]]), Some((true, Some("#ff8000".into()))));
        assert_eq!(ignoring(&[[65_535; 3], [0; 3]]), None, "two colors");
        assert_eq!(ignoring(&[]), None, "no color");
        // The last channel, the last color or both without a `,` after them.
        let written = |list: &str| {
            let p = settings(&[RESULT, ("mode", "2 /Int"), ("output/shouldIgnoreColors", "1 /Bool"), ("output/ignoreColors", list)])?;
            Some((p.ignore_white, p.ignore_color))
        };
        let orange = Some((true, Some("#ff8000".into())));
        for list in [
            "/Array :\n%_/Array : 65535 /Int , 32896 /Int , 0 /Int ; ,\n%_;",
            "/Array :\n%_/Array : 65535 /Int , 32896 /Int , 0 /Int , ;\n%_;",
            "/Array :\n%_/Array : 65535 /Int , 32896 /Int , 0 /Int ;\n%_;",
        ] {
            assert_eq!(written(list), orange, "{list}");
        }
        for list in [
            "/Array :\n%_/Array : 65535 /Int , 32896 /Int ; ,\n%_;",
            "/Array :\n%_/Array : 65535 /Int , 32896 /Int , 0 /Int , 0 /Int ; ,\n%_;",
            "/Array :\n%_/Array : 65535 /Int , 32896 /Int , 65536 /Int ; ,\n%_;",
        ] {
            assert_eq!(written(list), None, "{list}");
        }
        let red = colors_ignored(&[[65_535, 0, 0]]);
        let both = [
            RESULT,
            ("mode", "2 /Int"),
            ("output/ignorewhite", "1 /Bool"),
            ("output/shouldIgnoreColors", "1 /Bool"),
            ("output/ignoreColors", red.as_str()),
        ];
        assert_eq!(settings(&both), None, "white and red");
    }

    /// A tracing that can't be live is the group of its drawn art, under its own name, and its
    /// source image doesn't show.
    #[test]
    fn a_tracing_that_cant_be_live_keeps_its_drawn_art_and_hides_its_source_image() {
        let color = ("mode", "0 /Int");
        for options in [
            &[("visualize", "2 /Int"), color][..],
            &[("visualize", "0 /Int")],
            &[RESULT, ("mode", "7 /Int")],
            &[RESULT, color, ("ip/LibraryName", "(Brand Colors) /UnicodeString")],
            &[RESULT, color, ("ip/PathFidelity", "140 /Real")],
            &[RESULT, color, ("ip/NoiseFidelity", "(many) /String")],
            &[RESULT, color, ("tracing/fills", "0 /Bool")],
        ] {
            let (art, warnings) = read(&(source(options) + &drawn("") + &end()));
            let [image, tracing] = art.as_slice() else { panic!("{options:?}: {art:#?}") };
            assert!(!image.visible && tracing.visible, "{options:?}");
            assert!(tracing.extras().trace.is_none(), "{options:?}");
            assert_eq!((tracing.name.as_deref(), tracing.opacity), (Some("Badge"), 0.4), "{options:?}");
            assert!(warnings.iter().any(|w| w == DRAWN), "{options:?}: {warnings:?}");
        }
    }

    #[test]
    fn a_tracing_without_its_drawn_art_or_with_other_art_first_makes_no_object() {
        let other = format!("0 0 0 0 0 1 0 Xa\n{}f\n", ai::rect(0.0, 0.0, 5.0, 5.0));
        // With a source image left hidden, there is a note.
        for (art, objects, noted) in [
            (source(&SIX_COLORS) + &end(), 1, true),
            (source(&SIX_COLORS), 1, true),
            (source(&SIX_COLORS) + &other + &drawn("") + &end(), 3, true),
            (drawn("") + &end(), 1, false),
        ] {
            let (read, warnings) = read(&art);
            assert_eq!(read.len(), objects, "{read:#?}");
            assert!(read.iter().all(|n| n.extras().trace.is_none()));
            assert_eq!(warnings.iter().any(|w| w == DRAWN), noted, "{warnings:?}");
        }
    }
}
