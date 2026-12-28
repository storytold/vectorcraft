use vectorcraft_tools::distort::perspective::GridDefinition;

use crate::i18n::LangExt as _;

/// A preset's Units row names its unit in the interface language.
#[test]
fn the_units_row_names_the_unit_in_the_interface_language() {
    let pt = crate::i18n::Lang::from_code("pt-br").expect("pt-br registered");
    let millimeters = crate::i18n::tr(pt, "Millimeters");
    assert_ne!(millimeters, "Millimeters", "pt-br translates Millimeters");
    let preset = GridDefinition { units: "millimeters".into(), ..GridDefinition::default() };
    crate::i18n::set_current(pt);
    let rows = super::details(&preset);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let units = rows.iter().find(|(l, _)| *l == crate::i18n::tr(pt, "Units:")).map(|(_, v)| v.as_str());
    assert_eq!(units, Some(millimeters), "{rows:?}");
}
