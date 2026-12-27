use crate::i18n::LangExt as _;

/// The `{n} ppi` row keeps the number first and a space before the unit, so every reader of the row (the
/// resolution fields' units) can show the unit after the number.
#[test]
// test-lint: allow census the rule is about the row of each language's catalog
fn every_catalog_writes_the_ppi_unit_after_the_number() {
    for lang in crate::i18n::Lang::all() {
        let row = crate::i18n::tr(lang, "{n} ppi");
        let unit = row.strip_prefix("{n}").unwrap_or_default();
        assert!(unit.starts_with(char::is_whitespace) && !unit.trim().is_empty(), "{}: {row:?}", lang.code());
    }
}
