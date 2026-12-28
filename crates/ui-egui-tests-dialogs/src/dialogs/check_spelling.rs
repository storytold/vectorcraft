pub(crate) use vectorcraft_ui_egui::dialogs::check_spelling::*;

mod tests {
    #[test]
    fn test_extract_sentence_context() {
        let text = "First sentence. Here is teh sample typo! Third sentence.";
        let (before, word, after) = super::extract_sentence_context(text, 24..27);
        assert_eq!(word, "teh");
        assert_eq!(before, "Here is ");
        assert_eq!(after, " sample typo!");

        let single = "Hello world";
        let (b, w, a) = super::extract_sentence_context(single, 6..11);
        assert_eq!(w, "world");
        assert_eq!(b, "Hello ");
        assert_eq!(a, "");

        #[allow(clippy::reversed_empty_ranges)]
        let (b_inv, w_inv, a_inv) = super::extract_sentence_context(single, 10..5);
        assert!(w_inv.is_empty() && b_inv.is_empty() && a_inv.is_empty());

        // Multibyte UTF-8 regression test (e.g. 61 copies of 'é', which is 122 bytes)
        let after_multibyte = format!("word {}", "é".repeat(70));
        let (b_mb, w_mb, a_mb) = super::extract_sentence_context(&after_multibyte, 0..4);
        assert_eq!(w_mb, "word");
        assert_eq!(b_mb, "");
        assert!(a_mb.ends_with('…'));

        let before_multibyte = format!("{} typo end.", "é".repeat(70));
        let typo_start = "é".repeat(70).len() + 1;
        let typo_end = typo_start + 4;
        let (b_mb2, w_mb2, a_mb2) = super::extract_sentence_context(&before_multibyte, typo_start..typo_end);
        assert_eq!(w_mb2, "typo");
        assert!(b_mb2.starts_with('…'));
        assert_eq!(a_mb2, " end.");

        // Stale / out-of-bounds or non-char boundary offsets never panic
        let (b_oob, w_oob, a_oob) = super::extract_sentence_context(single, 5..50);
        assert!(w_oob.is_empty() && b_oob.is_empty() && a_oob.is_empty());

        let utf8_sample = "Héllo world";
        let (b_mid, w_mid, a_mid) = super::extract_sentence_context(utf8_sample, 2..4);
        assert!(w_mid.is_empty() && b_mid.is_empty() && a_mid.is_empty());
    }

    #[test]
    fn test_extract_sentence_context_multiline() {
        let text = "First sentence.\nSecond line with teh typo.\nThird line ends.";
        let range = text.find("teh").map(|idx| idx..idx + 3).unwrap();
        let (before, word, after) = super::extract_sentence_context(text, range);
        assert_eq!(word, "teh");
        assert_eq!(before, "Second line with ");
        assert_eq!(after, " typo.");
        assert!(!before.contains("First"));
        assert!(!after.contains("Third"));

        let text2 = "Far before. Near before.\nLine with teh typo. Near after.\nFar after.";
        let range2 = text2.find("teh").map(|idx| idx..idx + 3).unwrap();
        let (b2, w2, a2) = super::extract_sentence_context(text2, range2);
        assert_eq!(w2, "teh");
        assert_eq!(b2, "Line with ");
        assert_eq!(a2, " typo.");
        assert!(!b2.contains("Near before"));
        assert!(!a2.contains("Near after"));
    }
}
