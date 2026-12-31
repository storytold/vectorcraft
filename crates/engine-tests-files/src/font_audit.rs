use vectorcraft_engine::font_export::{Features, GlyphFilter};

mod tests {
    use super::*;

    #[test]
    fn glyph_filters_keep_nested_component_sources_and_custom_metrics() {
        let mapped = [('+', 0), ('A', 1), ('B', 2), ('C', 3), ('\u{0301}', 4), ('\u{0316}', 5)];
        let features = Features {
            components: r"B=A+\u{002B}@5:0,C=B".into(),
            glyph_metrics: [('A', crate::font_export::GlyphMetrics { advance: 500, left_bearing: 20 })].into(),
            base_anchors: "A=top:200:700".into(),
            mark_anchors: r"\u{0301}=top:100:0,\u{0316}=bottom:100:0".into(),
            ..Default::default()
        };
        assert_eq!(GlyphFilter::All.characters(&mapped, &features, None), Ok(None));
        assert_eq!(GlyphFilter::ComponentSources.characters(&mapped, &features, None), Ok(Some(['+', 'A', 'B'].into())));
        assert_eq!(GlyphFilter::ComposedGlyphs.characters(&mapped, &features, None), Ok(Some(['B', 'C'].into())));
        assert_eq!(GlyphFilter::CustomMetrics.characters(&mapped, &features, None), Ok(Some(['A'].into())));
        assert_eq!(GlyphFilter::AttachedMarks.characters(&mapped, &features, None), Ok(Some(['\u{0301}'].into())));
        for malformed in
            [Features { mark_anchors: "invalid".into(), ..features.clone() }, Features { base_anchors: "Z=top:200:700".into(), ..features.clone() }]
        {
            assert!(GlyphFilter::AttachedMarks.characters(&mapped, &malformed, None).is_err());
        }
        for rule in ["B=A+invalid", "B=A+Z", "Z=A", "B=A@invalid", "B=A,B=C"] {
            let malformed = Features { components: rule.into(), ..features.clone() };
            assert!(GlyphFilter::ComponentSources.characters(&mapped, &malformed, None).is_err(), "{rule}");
            assert!(GlyphFilter::ComposedGlyphs.characters(&mapped, &malformed, None).is_err(), "{rule}");
        }
        let malformed = Features { weight_masters: "A=Z".into(), ..features };
        assert!(GlyphFilter::WeightMasters.characters(&mapped, &malformed, None).is_err());
    }
}
