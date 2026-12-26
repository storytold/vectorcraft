//! Where the font metrics of Create Font lie on the glyph artboards: the ascender, the cap height, the x-height, the
//! baseline and the descender, as heights in the document. Only the artboards and the font settings are read, not the
//! artwork.

use crate::font_export::{KEY, default_baseline, glyph_artboards, named_glyph_artboards};
use crate::font_opentype::FontMetrics;
use craft_geom::Rect;
use std::borrow::Cow;
use vectorcraft_doc::Document;

/// A font metric that has a guide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricLine {
    /// The line that glyphs sit on.
    Baseline,
    /// The height of the lowercase x.
    XHeight,
    /// The height of flat-topped capitals.
    CapHeight,
    /// The font's ascent above the baseline.
    Ascender,
    /// The font's descent below the baseline.
    Descender,
}

impl MetricLine {
    /// The name of the metric, in English.
    pub fn label(self) -> &'static str {
        match self {
            Self::Baseline => "Baseline",
            Self::XHeight => "X-height",
            Self::CapHeight => "Cap height",
            Self::Ascender => "Ascender",
            Self::Descender => "Descender",
        }
    }
}

/// The font settings that place the guides.
#[derive(Clone, Debug, PartialEq)]
pub struct GuideSettings<'a> {
    /// The characters of the artboards in artboard order; empty when the artboards are mapped by name.
    pub sequence: Cow<'a, str>,
    /// The baseline's distance from the top of an artboard that is 1,000 units high.
    pub baseline: u16,
    /// The metrics in font units. The ascender and descender default from the baseline.
    pub metrics: FontMetrics,
}

impl GuideSettings<'_> {
    /// The settings with a sequence of their own.
    pub fn into_owned(self) -> GuideSettings<'static> {
        GuideSettings { sequence: Cow::Owned(self.sequence.into_owned()), baseline: self.baseline, metrics: self.metrics }
    }

    /// The settings saved in `doc`, or the defaults of an export when it has none.
    fn saved(doc: &Document) -> Result<GuideSettings<'static>, String> {
        #[derive(serde::Deserialize)]
        struct Saved {
            #[serde(default)]
            sequence: String,
            #[serde(default = "default_baseline")]
            baseline: u16,
            #[serde(default)]
            features: SavedFeatures,
        }
        #[derive(Default, serde::Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct SavedFeatures {
            #[serde(deserialize_with = "FontMetrics::deserialize_object")]
            font_metrics: FontMetrics,
        }
        let Some(value) = doc.unknown.get(KEY) else {
            return Ok(GuideSettings { sequence: Cow::Borrowed(""), baseline: default_baseline(), metrics: FontMetrics::default() });
        };
        let object = value.as_object().ok_or("Specify a font settings object.")?;
        if object.get("features").is_some_and(|features| features.as_object().is_none()) {
            return Err("Specify a font features object.".into());
        }
        let saved = <Saved as serde::Deserialize>::deserialize(value).map_err(|error| error.to_string())?;
        Ok(GuideSettings { sequence: Cow::Owned(saved.sequence), baseline: saved.baseline, metrics: saved.features.font_metrics })
    }
}

/// The glyph artboards of a drawing and the heights of its font metrics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MetricGuides {
    boards: Vec<(usize, Rect)>,
    baseline: u16,
    /// Each metric with its height above the baseline in font units.
    heights: Vec<(MetricLine, i16)>,
}

impl MetricGuides {
    /// The guides of `doc` with `settings`, or with its saved font settings when there are none. An error when the
    /// settings or the names of the glyph artboards cannot be used for a font.
    pub fn of(doc: &Document, settings: Option<GuideSettings<'_>>) -> Result<Self, String> {
        let GuideSettings { sequence, baseline, metrics } = match settings {
            Some(settings) => settings,
            None => GuideSettings::saved(doc)?,
        };
        if baseline > 1000 {
            return Err("Use an integer baseline from 0 to 1,000.".into());
        }
        metrics.validate(baseline as i16)?;
        let nominal = glyph_artboards(doc, &sequence)?.into_iter().map(|(_, index)| index);
        let mut indices: Vec<usize> = nominal.chain(named_glyph_artboards(doc)?.into_values()).collect();
        indices.sort_unstable();
        let boards = indices.into_iter().map(|index| (index, doc.artboards[index].rect)).filter(|(_, rect)| usable_glyph_artboard(*rect));
        let (ascender, descender) = metrics.vertical(baseline as i16);
        let heights = [
            (MetricLine::Baseline, Some(0)),
            (MetricLine::XHeight, metrics.x_height),
            (MetricLine::CapHeight, metrics.cap_height),
            (MetricLine::Ascender, Some(ascender)),
            (MetricLine::Descender, Some(descender)),
        ];
        Ok(Self { boards: boards.collect(), baseline, heights: heights.into_iter().filter_map(|(line, height)| Some((line, height?))).collect() })
    }

    /// The glyph artboards, each with its index in the document, in artboard order.
    pub fn boards(&self) -> &[(usize, Rect)] {
        &self.boards
    }

    /// Each metric with its document y on the glyph artboard `rect`, the baseline first.
    pub fn lines(&self, rect: Rect) -> impl Iterator<Item = (MetricLine, f64)> + '_ {
        self.heights.iter().map(move |&(line, height)| (line, rect.y0 + rect.height() * ((f64::from(self.baseline) - f64::from(height)) / 1000.)))
    }
}

/// Whether a glyph artboard can have this size.
fn usable_glyph_artboard(rect: Rect) -> bool {
    rect.is_finite() && rect.width() > 0. && rect.height() > 0. && (1000. / rect.height()).is_finite()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A session with an artboard for `A` and one of another size and place for `x`.
    fn session() -> crate::Session {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let mut small = doc.artboards[0].clone();
        small.id += 1;
        small.name = "x".into();
        small.rect = Rect::new(700., 100., 900., 600.);
        doc.artboards.push(small);
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session
    }

    fn guides(session: &crate::Session) -> Result<MetricGuides, String> {
        MetricGuides::of(&session.doc().unwrap().doc, None)
    }

    /// The document y of `line` on the artboard `index`.
    fn height(guides: &MetricGuides, index: usize, line: MetricLine) -> Option<f64> {
        let (_, rect) = *guides.boards().iter().find(|(board, _)| *board == index)?;
        guides.lines(rect).find(|(found, _)| *found == line).map(|(_, y)| y)
    }

    fn near(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() < 1e-6)
    }

    #[test]
    fn saved_metrics_are_placed_on_artboards_of_every_size() {
        let mut session = session();
        let metrics = json!({"ascent": 900, "descent": -250, "capHeight": 700, "xHeight": 500});
        let settings = json!({"family": "Guides", "baseline": 750, "features": {"fontMetrics": metrics}});
        session.execute("document.setFontSettings", &settings).unwrap();
        let shown = guides(&session).unwrap();
        for (line, on_a, on_x) in [
            (MetricLine::Ascender, -150., 25.),
            (MetricLine::CapHeight, 50., 125.),
            (MetricLine::XHeight, 250., 225.),
            (MetricLine::Baseline, 750., 475.),
            (MetricLine::Descender, 1000., 600.),
        ] {
            assert!(near(height(&shown, 0, line), on_a), "{line:?} on A: {shown:?}");
            assert!(near(height(&shown, 1, line), on_x), "{line:?} on x: {shown:?}");
        }
        session.execute("edit.undo", &json!({})).unwrap();
        let before = guides(&session).unwrap();
        assert!(near(height(&before, 0, MetricLine::Baseline), 800.), "undo returns the default baseline: {before:?}");
        assert_eq!(height(&before, 0, MetricLine::CapHeight), None, "a cap height that is not set has no guide");
    }

    #[test]
    fn unsaved_settings_replace_the_saved_ones() {
        let mut session = session();
        session.execute("artboard.rename", &json!({"index": 1, "name": "Sketches"})).unwrap();
        session.execute("document.setFontSettings", &json!({"family": "Guides", "baseline": 750})).unwrap();
        assert_eq!(height(&guides(&session).unwrap(), 1, MetricLine::Baseline), None);
        let doc = &session.doc().unwrap().doc;
        let draft = GuideSettings { sequence: "gh".into(), baseline: 600, metrics: FontMetrics::default() };
        let shown = MetricGuides::of(doc, Some(draft.clone())).unwrap();
        assert!(near(height(&shown, 0, MetricLine::Baseline), 600.), "{shown:?}");
        assert!(near(height(&shown, 1, MetricLine::Baseline), 400.), "{shown:?}");
        assert!(MetricGuides::of(doc, Some(GuideSettings { baseline: 1001, ..draft.clone() })).is_err());
        assert!(MetricGuides::of(doc, Some(GuideSettings { sequence: "g".into(), ..draft })).is_err(), "one character for two artboards");
    }

    #[test]
    fn fitted_margins_leave_the_guides_in_place() {
        let mut session = session();
        session.execute("document.setFontSettings", &json!({"family": "Guides", "baseline": 750})).unwrap();
        let before = guides(&session).unwrap();
        session.execute("document.setFontSettings", &json!({"family": "Guides", "baseline": 750, "autoSpace": true, "margin": 90})).unwrap();
        assert_eq!(guides(&session).unwrap(), before);
    }

    #[test]
    fn only_usable_glyph_artboards_have_guides() {
        let mut session = session();
        let mut doc = (*session.doc().unwrap().doc).clone();
        let mut board = |name: &str, rect: Rect| {
            let mut added = doc.artboards[0].clone();
            added.id = doc.artboards.len() as u32 + 10;
            (added.name, added.rect) = (name.into(), rect);
            doc.artboards.push(added);
        };
        board("Sketches", Rect::new(1000., 0., 1100., 100.));
        board("glyph:A.alt", Rect::new(1200., 0., 1300., 100.));
        board("Z", Rect::new(1400., 0., 1500., 0.));
        session.add_document(doc.clone(), None);
        let shown: Vec<usize> = guides(&session).unwrap().boards().iter().map(|(index, _)| *index).collect();
        assert_eq!(shown, [0, 1, 3], "the unmapped artboard and the one without a height have none");
        doc.artboards[1].name = "A".into();
        session.add_document(doc, None);
        assert!(guides(&session).is_err(), "two artboards for one character");
    }

    #[test]
    fn the_baseline_is_inside_a_tiny_glyph_artboard() {
        let mut doc = Document::new(600., 1000.);
        let rect = Rect::new(0., 0., 100., 1e-160);
        doc.artboards[0].name = "A".into();
        doc.artboards[0].rect = rect;
        let guides = MetricGuides::of(&doc, None).unwrap();
        let y = height(&guides, 0, MetricLine::Baseline).unwrap();
        assert!(rect.y0 < y && y < rect.y1, "baseline at {y}");
    }

    #[test]
    fn unusable_saved_settings_have_no_guides() {
        let session = session();
        for settings in [
            json!({"baseline": "low"}),
            json!({"features": {"fontMetrics": {"ascent": 0, "descent": 0}}}),
            json!(["A", 800, {}]),
            json!({"features": [{}]}),
            json!({"features": {"fontMetrics": [900, -250, 0, 700, 500, 300]}}),
        ] {
            let mut doc = (*session.doc().unwrap().doc).clone();
            doc.unknown.insert(KEY.into(), settings.clone());
            assert!(MetricGuides::of(&doc, None).is_err(), "{settings}");
        }
    }
}
