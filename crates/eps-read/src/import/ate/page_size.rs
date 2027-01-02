//! The font size and the character scales of type that a file's page draws. A page gives the drawn
//! width and height of an em alone: 40 pt type at 125% Vertical Scale and 50 pt type at 80%
//! Horizontal Scale draw the same. The text document of the editing data tells them apart.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::text::FONT_SIZE;
use vectorcraft_doc::{CharStyle, Document, NodeKind, TextKind, TextObject, cancel};

use super::super::ai;
use super::super::native::{MAX_TEXT, letters};
use super::super::text::postscript_form;
use super::{FrameKind, Story, Style, Texts, Val, frame_turn};

/// The most different settings of one text that are compared with the page's. A text with more keeps
/// the sizes the page gives it.
const MAX_SETTINGS: usize = 32;

/// The maximum number of units larger than a point that [`agreed_sizes`] tries, counting the pages' units
/// and the Large Canvas scale together. With more units, type keeps the sizes the page gives it.
const MAX_UNITS: usize = 9;

/// How far a drawn em may be from the text document's, in points, or as a share of it when that is
/// more: a page rounds its matrices.
const EM_ROUNDING: (f64, f64) = (0.002, 1e-4);

/// The leading of imported lines is rounded to thousandths of a point.
const LEADING_ROUNDING: f64 = 0.001;

/// Recovers font sizes and character scales from the editing data when the letters, font, and drawn
/// em match. `units` are the pages' user-space units in points, and the data can be at its large canvas
/// scale too ([`ai::data_units`]). Ambiguous matches keep the page's sizes.
/// Cancellation can leave some type changed. The caller checks for cancellation.
pub fn recover_ai_page_sizes(doc: &mut Document, decoded: &[u8], units: &[f64]) {
    if holds_sized_type(doc)
        && let Some(texts) = Texts::read(decoded)
    {
        texts.recover_page_sizes(doc, &ai::data_units(units, ai::canvas_scale(decoded)));
    }
}

/// Checks whether `doc` holds horizontal point or area type.
pub fn holds_sized_type(doc: &Document) -> bool {
    let mut found = false;
    doc.walk(|n| found |= matches!(&n.kind, NodeKind::Text(t) if is_sized(t)));
    found
}

/// Is `t` horizontal point or area type, whose settings are compared?
fn is_sized(t: &TextObject) -> bool {
    !t.vertical && matches!(t.kind, TextKind::Point | TextKind::Area { .. })
}

/// How a run of a story is set.
#[derive(Clone, Debug, PartialEq)]
struct Setting {
    /// The PostScript name its font has, by its family and style.
    font: String,
    /// The original names when the family has no ASCII letters or digits.
    names: Option<(String, String)>,
    /// The PostScript name its font record keeps, when the family and style don't give it.
    postscript: Option<String>,
    /// The font size on the art, its frame's scale included.
    size: f64,
    /// The character scales, as shares of 1.
    h_scale: f64,
    v_scale: f64,
}

/// The runs of a story's text or of a part of it: how many letters each has, and how it is set. Empty
/// when that isn't known.
type Settings = Vec<(usize, Setting)>;

/// The local font size, Horizontal Scale and Vertical Scale of a run of a text object.
type Sizes = [f64; 3];

impl Setting {
    /// How type of `style` in a frame of scale `scale` is set. `None` when its font isn't known.
    fn of(style: &Style, scale: f64) -> Option<Self> {
        let (family, face, _, postscript) = style.font.as_ref()?;
        let (font, size) = (postscript_form(family, face), style.size * scale);
        let names = (!has_postscript_family(family)).then(|| (family.clone(), face.clone()));
        Some(Self { font, names, postscript: postscript.clone(), size, h_scale: style.h_scale, v_scale: style.v_scale })
    }

    /// Checks the font by its family and style or its PostScript name.
    fn same_font(&self, style: &CharStyle) -> bool {
        if let Some((family, face)) = &self.names {
            return style.font_family == *family && style.font_style == *face;
        }
        if !has_postscript_family(&style.font_family) {
            return false;
        }
        let font = postscript_form(&style.font_family, &style.font_style);
        font.eq_ignore_ascii_case(&self.font) || self.postscript.as_ref().is_some_and(|name| font.eq_ignore_ascii_case(name))
    }

    /// The sizes that give type of `t` in `style` this setting, on a page `unit` times as large as the
    /// art, when the page draws it so.
    fn sizes(&self, t: &TextObject, style: &CharStyle, unit: f64) -> Option<Sizes> {
        let scale = t.style_scale()?;
        let (points, wide) = (self.size * unit, scale.points * scale.horizontal);
        let near = |drawn: f64, want: f64| (drawn - want).abs() <= EM_ROUNDING.0.max(want * EM_ROUNDING.1);
        let drawn = self.same_font(style)
            && near(style.size * style.v_scale / 100.0 * scale.points, points * self.v_scale)
            && near(style.size * style.h_scale / 100.0 * wide, points * self.h_scale);
        let size = points / scale.points;
        drawn.then_some([size, self.h_scale / scale.horizontal * 100.0, self.v_scale * 100.0])
    }
}

/// Checks whether the family survives PostScript name normalization.
fn has_postscript_family(family: &str) -> bool {
    family.bytes().any(|c| c.is_ascii_alphanumeric())
}

/// How each run of `story` is set, when it is horizontal point or area type of one frame that doesn't
/// stretch, slant or mirror it, in known fonts.
fn settings_of_runs(story: &Story) -> Option<Vec<Setting>> {
    let [frame @ (FrameKind::Point(_) | FrameKind::Area(..))] = story.frames.as_slice() else { return None };
    let (scale, turn) = frame_turn(frame, false).filter(|_| !story.vertical)?;
    let [a, b, c, d, ..] = turn.as_coeffs();
    if (a - d).abs() > 1e-6 || (b + c).abs() > 1e-6 {
        return None;
    }
    story.runs.iter().map(|(_, style)| Setting::of(style, scale)).collect()
}

/// The letters of `text`, the text of `story`, and how each run of them is set: of all of it, of each of
/// its paragraphs, and of each line the file lays it out in, since an import can keep them apart. No
/// settings are known for a story that can't be read (`None`) or that [`settings_of_runs`] turns down.
fn settings_of(text: &str, story: Option<&Story>) -> Vec<(Arc<str>, Settings)> {
    let set = story.and_then(settings_of_runs).unwrap_or_default();
    let runs = story.map(|story| story.runs.as_slice()).unwrap_or_default();
    let run_of = runs.iter().enumerate().flat_map(|(i, (count, _))| std::iter::repeat_n(i, *count)).chain(std::iter::repeat(usize::MAX));
    let chars: Vec<(char, usize)> = text.chars().zip(run_of).collect();
    // A page draws the hyphen a line is broken with as a letter of the line.
    let part = |chars: &[(char, usize)], hyphen: bool| {
        let (mut all, mut runs, mut known) = (String::new(), Settings::new(), true);
        for run in chars.chunk_by(|a, b| a.1 == b.1) {
            // A soft hyphen is drawn only where a line is broken at it.
            let text = letters(&run.iter().map(|(c, _)| *c).filter(|c| *c != '\u{ad}').collect::<String>());
            if text.is_empty() {
                continue;
            }
            all.push_str(&text);
            match run.first().and_then(|(_, i)| set.get(*i)) {
                Some(setting) => {
                    let count = text.chars().count();
                    if let Some((length, previous)) = runs.last_mut()
                        && *previous == *setting
                    {
                        *length += count;
                    } else {
                        runs.push((count, setting.clone()));
                    }
                }
                None => known = false,
            }
        }
        if hyphen {
            all.push('-');
            if let Some((count, _)) = runs.last_mut() {
                *count += 1;
            }
        }
        (Arc::<str>::from(all), if known { runs } else { Settings::new() })
    };
    let ends = story.map(|story| story.laid_out.as_slice()).unwrap_or_default();
    let starts = std::iter::once(0).chain(ends.iter().map(|(end, _)| *end));
    let mut out = vec![part(&chars, false)];
    out.extend(chars.split(|(c, _)| matches!(c, '\r' | '\x03')).map(|chars| part(chars, false)));
    out.extend(starts.zip(ends).filter_map(|(from, (to, hyphen))| Some(part(chars.get(from..*to)?, *hyphen))));
    out
}

/// A piece of a run of a text object: the run's index, and the piece's text.
type Piece<'a> = (usize, &'a str);

/// The lines of `t`, each as the pieces of runs it has.
fn lines_of(t: &TextObject) -> Vec<Vec<Piece<'_>>> {
    let mut lines = vec![vec![]];
    for (i, run) in t.runs.iter().enumerate() {
        for (nth, piece) in run.text.split(['\n', '\u{2028}']).enumerate() {
            if nth > 0 {
                lines.push(vec![]);
            }
            if let Some(line) = lines.last_mut() {
                line.push((i, piece));
            }
        }
    }
    lines
}

/// The letters of `text` of a page, a soft hyphen as the hyphen it is drawn as.
fn drawn_letters(text: &str) -> Arc<str> {
    letters(&text.replace('\u{ad}', "-"))
}

/// The letters of a line of [`lines_of`].
fn letters_of(line: &[Piece<'_>]) -> Arc<str> {
    drawn_letters(&line.iter().map(|(_, text)| *text).collect::<String>())
}

/// The result of comparing story sizes with the page.
enum MatchedSizes {
    /// Recovered sizes for each piece with letters.
    Fits(Vec<Option<Sizes>>),
    /// The story sizes cannot be determined or assigned to the page's runs.
    Ambiguous,
}

/// Matches a story's drawn sizes and checks whether its sizes fit the page's runs.
fn sizes_of(settings: &Settings, t: &TextObject, pieces: &[Piece<'_>], unit: f64) -> Option<MatchedSizes> {
    let mut set = settings.iter().flat_map(|(count, setting)| std::iter::repeat_n(setting, *count));
    let mut out: Vec<Option<Sizes>> = Vec::with_capacity(pieces.len());
    let mut fits = true;
    for (run, text) in pieces {
        let style = &t.runs.get(*run)?.style;
        let mut sizes: Option<Sizes> = None;
        let mut last: Option<&Setting> = None;
        for _ in drawn_letters(text).chars() {
            let setting = set.next()?;
            if last.is_some_and(|last| std::ptr::eq(last, setting)) {
                continue;
            }
            last = Some(setting);
            let here = setting.sizes(t, style, unit)?;
            let [size, ..] = here;
            fits &= FONT_SIZE.contains(&size) && sizes.is_none_or(|before| alike(&before, &here));
            sizes = Some(here);
        }
        out.push(sizes);
    }
    Some(if fits { MatchedSizes::Fits(out) } else { MatchedSizes::Ambiguous })
}

/// Recovers sizes from a whole story or, in its absence, from matching lines. A known line that
/// disagrees with a whole-story match keeps the object at the page's sizes. Runs without letters can
/// take sizes from a neighbor drawn at the same size.
fn sizes_of_runs(stories: &HashMap<Arc<str>, Vec<Settings>>, t: &TextObject, lines: &[Vec<Piece<'_>>], units: &[f64]) -> Vec<Option<Sizes>> {
    let whole = lines.concat();
    let has_whole = stories.contains_key(&letters_of(&whole));
    let parts = if has_whole { std::slice::from_ref(&whole) } else { lines };
    // Of each run: whether it has letters, and the sizes of all of them so far.
    let mut runs: Vec<(bool, Option<Sizes>)> = vec![(false, None); t.runs.len()];
    for part in parts {
        let sizes = match part_sizes(stories, t, part, units) {
            Some(MatchedSizes::Fits(sizes)) => Some(sizes),
            _ => None,
        };
        if has_whole
            && lines.len() > 1
            && let Some(sizes) = &sizes
            && !agrees_with_lines(stories, t, lines, units, sizes)
        {
            return vec![None; t.runs.len()];
        }
        for (nth, (run, text)) in part.iter().enumerate() {
            if drawn_letters(text).is_empty() {
                continue;
            }
            let here = sizes.as_ref().and_then(|sizes| *sizes.get(nth)?);
            if let Some((lettered, known)) = runs.get_mut(*run) {
                *known = if *lettered { known.zip(here).filter(|(a, b)| alike(a, b)).map(|(a, _)| a) } else { here };
                *lettered = true;
            }
        }
    }
    take_from_neighbor(t.runs.iter().map(|r| &r.style).zip(&mut runs));
    take_from_neighbor(t.runs.iter().map(|r| &r.style).zip(&mut runs).rev());
    runs.into_iter().map(|(_, sizes)| sizes).collect()
}

/// Compares the stories for one part of the page. `None` means there is no match.
fn part_sizes(stories: &HashMap<Arc<str>, Vec<Settings>>, t: &TextObject, part: &[Piece<'_>], units: &[f64]) -> Option<MatchedSizes> {
    let settings = stories.get(&letters_of(part))?;
    agreed_sizes(settings, t, part, units)
}

/// Checks a whole-story match against lines whose sizes are known.
fn agrees_with_lines(
    stories: &HashMap<Arc<str>, Vec<Settings>>,
    t: &TextObject,
    lines: &[Vec<Piece<'_>>],
    units: &[f64],
    mut whole: &[Option<Sizes>],
) -> bool {
    lines.iter().all(|line| {
        let Some((expected, rest)) = whole.split_at_checked(line.len()) else { return false };
        whole = rest;
        match part_sizes(stories, t, line, units) {
            None => true,
            Some(MatchedSizes::Fits(sizes)) => same_sizes(expected, &sizes),
            Some(MatchedSizes::Ambiguous) => false,
        }
    })
}

/// Gives each run without letters or sizes the sizes of the run just before it in `runs`, when both are
/// drawn in the same size. Each run comes with whether it has letters.
fn take_from_neighbor<'a>(runs: impl Iterator<Item = (&'a CharStyle, &'a mut (bool, Option<Sizes>))>) {
    let mut before: Option<(&CharStyle, Option<Sizes>)> = None;
    for (style, (lettered, sizes)) in runs {
        if !*lettered
            && sizes.is_none()
            && let Some((other, taken)) = before
            && style_sizes(other) == style_sizes(style)
        {
            *sizes = taken;
        }
        before = Some((style, *sizes));
    }
}

/// Are `a` and `b` the same sizes, but for rounding?
fn alike(a: &Sizes, b: &Sizes) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
}

/// Checks that the sizes agree wherever there are letters.
fn same_sizes(a: &[Option<Sizes>], b: &[Option<Sizes>]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|pair| match pair {
            (Some(a), Some(b)) => alike(a, b),
            (a, b) => a.is_none() && b.is_none(),
        })
}

/// Returns sizes when matching stories agree and their sizes fit the page's runs.
fn agreed_sizes(settings: &[Settings], t: &TextObject, pieces: &[Piece<'_>], units: &[f64]) -> Option<MatchedSizes> {
    if settings.len() > MAX_SETTINGS || settings.iter().any(Vec::is_empty) {
        return Some(MatchedSizes::Ambiguous);
    }
    // Editing data can be in points where its page is in larger units.
    let larger = units.iter().copied().filter(|u| u.is_finite() && *u > 1.0);
    if larger.clone().nth(MAX_UNITS).is_some() {
        return Some(MatchedSizes::Ambiguous);
    }
    let units = std::iter::once(1.0).chain(larger);
    let mut found = units.flat_map(|unit| settings.iter().filter_map(move |s| sizes_of(s, t, pieces, unit)));
    let MatchedSizes::Fits(first) = found.next()? else { return Some(MatchedSizes::Ambiguous) };
    let same = |other| {
        let MatchedSizes::Fits(other) = other else { return false };
        same_sizes(&first, &other)
    };
    Some(if found.all(same) { MatchedSizes::Fits(first) } else { MatchedSizes::Ambiguous })
}

/// Reads the font size and character scales of a run.
fn style_sizes(style: &CharStyle) -> Sizes {
    [style.size, style.h_scale, style.v_scale]
}

/// Checks that recovery preserves size boundaries between runs on each line.
fn keeps_shaping_spans(t: &TextObject, lines: &[Vec<Piece<'_>>], sizes: &[Option<Sizes>]) -> bool {
    lines.iter().all(|line| {
        let mut previous = None;
        for (run, _) in line.iter().filter(|(_, text)| !text.is_empty()) {
            let Some(style) = t.runs.get(*run).map(|run| &run.style) else { continue };
            let drawn = style_sizes(style);
            let recovered = sizes.get(*run).copied().flatten().filter(|sizes| !alike(sizes, &drawn)).unwrap_or(drawn);
            if let Some((before, after)) = previous
                && (before == drawn) != (after == recovered)
            {
                return false;
            }
            previous = Some((drawn, recovered));
        }
        true
    })
}

/// Sets the runs of `t` in `sizes`. Each line stays where it is: a leading the lines step down by stays
/// as many points, and is Auto where that is the Auto leading of the new size.
fn resize(t: &mut TextObject, sizes: &[Option<Sizes>]) {
    let has_lines = matches!(t.kind, TextKind::Area { .. }) || t.runs.iter().any(|r| r.text.contains(['\n', '\u{2028}']));
    let auto = t.para.justification.clone();
    for (run, sizes) in t.runs.iter_mut().zip(sizes) {
        let Some(sizes @ [size, h_scale, v_scale]) = *sizes else { continue };
        let style = &mut run.style;
        if alike(&sizes, &style_sizes(style)) {
            continue;
        }
        let leading = style.leading.or_else(|| has_lines.then(|| auto.auto_leading_for(style.size)));
        style.leading = leading.filter(|l| (l - auto.auto_leading_for(size)).abs() > LEADING_ROUNDING);
        (style.size, style.h_scale, style.v_scale) = (size, h_scale, v_scale);
    }
}

impl Texts {
    /// Recovers page text sizes from stories with the same letters, font, and drawn em.
    /// Keeps the page's sizes when recovery is ambiguous or changes shaping spans.
    pub(in crate::import) fn recover_page_sizes(&self, doc: &mut Document, units: &[f64]) {
        let (mut page, mut texts) = (Vec::new(), HashSet::new());
        doc.walk(|n| {
            if let NodeKind::Text(t) = &n.kind
                && is_sized(t)
            {
                let lines = lines_of(t);
                texts.insert(letters_of(&lines.concat()));
                texts.extend(lines.iter().map(|line| letters_of(line)));
                page.push(n.id);
            }
        });
        texts.remove("");
        if texts.is_empty() {
            return;
        }
        let Some(stories) = self.settings_of_texts(&texts).filter(|stories| !stories.is_empty()) else { return };
        let paths = doc.index_paths(page.iter().copied());
        for id in page {
            if cancel::is_cancelled() {
                return;
            }
            let Some(node) = paths.get(&id).and_then(|path| doc.node_mut_at(path)) else { continue };
            if let NodeKind::Text(t) = &mut node.kind {
                let lines = lines_of(t);
                let sizes = sizes_of_runs(&stories, t, &lines, units);
                if keeps_shaping_spans(t, &lines, &sizes) {
                    resize(t, &sizes);
                }
            }
        }
    }

    /// The different settings the stories and their parts have for each of `texts` ([`settings_of`]), at
    /// most one more than [`MAX_SETTINGS`] of each. `None` when not every story could be looked at.
    fn settings_of_texts(&self, texts: &HashSet<Arc<str>>) -> Option<HashMap<Arc<str>, Vec<Settings>>> {
        let mut out: HashMap<Arc<str>, Vec<Settings>> = HashMap::new();
        let mut left = MAX_TEXT;
        for (i, story) in self.stories.iter().enumerate() {
            if cancel::is_cancelled() {
                return None;
            }
            let Some(text) = story.get("0").and_then(|s| s.get("0")).and_then(Val::str) else { continue };
            // A story that can't be read has no size, and its letters count alone.
            let size = self.story_size(i).map(|(_, size)| size);
            left = left.checked_sub(size.unwrap_or(text.len()))?;
            let read = size.and_then(|_| self.story(i));
            for (text, settings) in settings_of(text, read.as_ref()) {
                if !texts.contains(&text) {
                    continue;
                }
                let known = out.entry(text).or_default();
                if known.len() <= MAX_SETTINGS && !known.contains(&settings) {
                    known.push(settings);
                }
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::tests_native::{draw_type, native_with_text, set_in, type_document};

    const TALL: &str = "/0 0 /1 40.0 /7 1.25";

    /// Reads point stories with the same setup as the PDF recovery tests.
    fn read_stories(stories: &[(&str, &str)]) -> Texts {
        Texts::read(native_with_text("", &type_document(stories)).as_bytes()).unwrap()
    }

    #[test]
    fn recovery_tries_usable_units_up_to_the_limit() {
        let texts = read_stories(&[("Tall", TALL)]);
        let units: Vec<_> = [1.0, f64::NAN].into_iter().chain((0..=MAX_UNITS).map(|i| 2.0 + i as f64)).collect();
        let last_usable = 1.0 + MAX_UNITS as f64;
        let mut page = Document::new(200.0, 200.0);
        draw_type(&mut page, &[("Tall", 50.0 * last_usable, 80.0, None)]);
        let mut at_limit = page.clone();
        texts.recover_page_sizes(&mut at_limit, &units[..units.len() - 1]);
        assert_eq!(set_in(&at_limit), [("Tall".to_string(), 40.0 * last_usable, 100.0, 125.0, None)]);
        let kept = set_in(&page);
        texts.recover_page_sizes(&mut page, &units);
        assert_eq!(set_in(&page), kept);
    }

    #[test]
    fn too_many_settings_of_one_text_keep_the_page_sizes() {
        let styles: Vec<_> = (0..MAX_SETTINGS).map(|i| format!("/0 0 /1 {}.0", 60 + i)).collect();
        let mut stories: Vec<_> = std::iter::once(("Tall", TALL)).chain(styles.iter().map(|style| ("Tall", style.as_str()))).collect();
        let mut page = Document::new(200.0, 200.0);
        draw_type(&mut page, &[("Tall", 50.0, 80.0, None)]);
        let kept = set_in(&page);
        read_stories(&stories).recover_page_sizes(&mut page, &[1.0]);
        assert_eq!(set_in(&page), kept);
        stories.truncate(MAX_SETTINGS);
        read_stories(&stories).recover_page_sizes(&mut page, &[1.0]);
        assert_eq!(set_in(&page), [("Tall".to_string(), 40.0, 100.0, 125.0, None)]);
    }

    #[test]
    fn exhausting_the_story_budget_keeps_every_page_size() {
        let mut texts = read_stories(&[("First", TALL), ("Second", TALL)]);
        let mut page = Document::new(200.0, 200.0);
        draw_type(&mut page, &[("First", 50.0, 80.0, None)]);
        draw_type(&mut page, &[("Second", 50.0, 80.0, None)]);
        let kept = set_in(&page);
        let mut within_budget = page.clone();
        texts.recover_page_sizes(&mut within_budget, &[1.0]);
        let recovered = set_in(&within_budget);
        assert_eq!(recovered.len(), 2);
        assert!(recovered.iter().all(|(_, size, ..)| *size == 40.0));

        // Supply only enough text to overflow the budget. Recovery never expands this story.
        let remaining = MAX_TEXT - "First".len() - "Second".len();
        let text = Val::Str("x".repeat(remaining + 1));
        texts.stories.push(Val::Dict([("0".into(), Val::Dict([("0".into(), text)].into()))].into()));
        texts.recover_page_sizes(&mut page, &[1.0]);
        assert_eq!(set_in(&page), kept);
    }

    #[test]
    fn fonts_with_no_ascii_family_characters_match_by_their_original_names() {
        let story = read_stories(&[("Tall", TALL)]).story(0).unwrap();
        let mut style = story.runs[0].1.clone();
        for (family, page_family, page_style, matches) in
            [("宋体", "黑体", "Regular", false), ("宋体", "宋体", "Regular", true), ("宋体", "宋体", "Italic", false), ("A B", "AB", "Regular", true)]
        {
            style.font = Some((family.into(), "Regular".into(), None, None));
            let setting = Setting::of(&style, 1.0).unwrap();
            let drawn = CharStyle { font_family: page_family.into(), font_style: page_style.into(), size: 50.0, h_scale: 80.0, ..Default::default() };
            let page = TextObject::point(craft_geom::Point::new(0.0, 0.0), "Tall", drawn.clone());
            assert_eq!(setting.sizes(&page, &drawn, 1.0).is_some(), matches, "{family}, {page_family} {page_style}");
        }
    }
}
