const JAPANESE: &str = "日本語の文字";
/// Every Hebrew-block character the Hebrew interface strings use (letters with their final
/// forms, maqaf, geresh and gershayim), in words, plus a word with points.
const HEBREW: &str = "עברית קובץ שכבות גזור הדבק ־ ט״ו צ׳ ךםןףץ אבגדהוזחטיכלמנסעפצקרשת שָׁלוֹם";

fn embeds(script: &str) -> bool {
    vectorcraft_text::CRAFT_FONTS.iter().any(|f| f.has_script(script))
}
