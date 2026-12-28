//! `XMPUtils`: composing paths, joining and separating array items, copying and removing properties.

use super::{PACKET, realm, string, thrown, truth};
use crate::xmp::list::{Joint, is_separator, separate};
use crate::xmp::merge::{How, Merged, is_internal, merge};
use crate::xmp::tree::{Data, Field, Tree};
use crate::xmp::{self, Form};
use crate::xmp_classes::utils::MADE;
use crate::{JsValue, LimitKind, Limits, RunErrorKind};

/// `m` has the metadata of [`PACKET`] and `n` none, `NS` is a registered namespace with the prefix
/// `ex`, and `names(x)` lists the properties of `x`.
fn setup(src: &str) -> String {
    format!(
        "var m = new XMPMeta({PACKET:?}), n = new XMPMeta(), DC = XMPConst.NS_DC, NS = 'http://example.com/ns/', U = XMPUtils, C = XMPConst;
        var ALL = C.APPEND_ALL_PROPERTIES, REPLACE = C.APPEND_REPLACE_OLD_VALUES, EMPTY = C.APPEND_DELETE_EMPTY_VALUES, COMMAS = C.SEPARATE_ALLOW_COMMAS;
        var names = function (x) {{
            var it = x.iterator(C.ITERATOR_JUST_CHILDREN), paths = [], p;
            while ((p = it.next()) !== null) paths.push(p.path);
            return paths.sort().join(' ');
        }};
        {src}"
    )
}

fn text(src: &str) -> String {
    string(&setup(src))
}

fn error(src: &str) -> String {
    thrown(&setup(src))
}

fn holds(src: &str) {
    truth(&setup(src));
}

const EVERY_NAME: &str = "dc:format dc:subject dc:title ex:thing xmp:CreatorTool";

#[test]
fn composed_paths_name_the_parts_of_a_value() {
    for (call, path) in [
        ("U.composeArrayItemPath(DC, 'subject', 2)", "dc:subject[2]"),
        ("U.composeArrayItemPath(DC, 'dc:subject', C.ARRAY_LAST_ITEM)", "dc:subject[last()]"),
        ("U.composeLanguageSelector(DC, 'title', 'fr-FR')", "dc:title[@xml:lang=\"fr-FR\"]"),
        ("U.composeStructFieldPath(NS, 'thing', NS, 'a')", "ex:thing/ex:a"),
        ("U.composeQualifierPath(DC, 'title[1]', C.NS_XML, 'lang')", "dc:title[1]/?xml:lang"),
        ("U.composeFieldSelector(NS, 'list', NS, 'a', 'say \"hi\"')", "ex:list[ex:a=\"say \"\"hi\"\"\"]"),
        ("U.composeFieldSelector(NS, 'list', NS, 'a', 1)", "ex:list[ex:a=\"1\"]"),
    ] {
        assert_eq!(text(call), path, "{call}");
    }
    assert_eq!(
        text(
            "[m.getProperty(DC, U.composeArrayItemPath(DC, 'subject', 2)).value, m.getProperty(DC, U.composeLanguageSelector(DC, 'title', 'fr-FR')).value,
              m.getProperty(NS, U.composeStructFieldPath(NS, 'thing', NS, 'a')).value,
              m.getProperty(DC, U.composeQualifierPath(DC, 'title[1]', C.NS_XML, 'lang')).value].join('|')"
        ),
        "two|Bonjour|1|x-default"
    );
    // The quotes of a field value are read back.
    holds(
        "n.appendArrayItem(NS, 'list', C.PROP_IS_STRUCT, null, C.PROP_IS_ARRAY); n.setStructField(NS, 'list[1]', NS, 'a', 'say \"hi\"');
         n.doesPropertyExist(NS, U.composeFieldSelector(NS, 'list', NS, 'a', 'say \"hi\"')) && !n.doesPropertyExist(NS, U.composeFieldSelector(NS, 'list', NS, 'a', 'hi'))",
    );
}

#[test]
fn a_path_of_a_wrong_argument_throws() {
    for (call, message) in [
        ("U.composeArrayItemPath(DC, 'subject', 0)", "RangeError: XMPUtils.composeArrayItemPath: the array index 0 is out of range"),
        ("U.composeArrayItemPath(DC, 'subject', 1e10)", "RangeError: XMPUtils.composeArrayItemPath: the array index 10000000000 is out of range"),
        ("U.composeArrayItemPath(DC, 'subject', '1')", "TypeError: XMPUtils.composeArrayItemPath: itemIndex is not a number"),
        ("U.composeArrayItemPath(DC, 7, 1)", "TypeError: XMPUtils.composeArrayItemPath: arrayName is not a string"),
        ("U.composeArrayItemPath(DC, 'a b', 1)", "Error: XMPUtils.composeArrayItemPath: a b is not a valid property name"),
        ("U.composeStructFieldPath(NS, 'thing', NS, 'a/b')", "Error: XMPUtils.composeStructFieldPath: a/b is not a valid property name"),
        ("U.composeStructFieldPath(NS, 'thing', C.NS_RDF, 'a')", "Error: XMPUtils.composeStructFieldPath: a is not a valid property name"),
        ("U.composeQualifierPath(DC, 'title', NS)", "TypeError: XMPUtils.composeQualifierPath: qualName is not a string"),
        ("U.composeFieldSelector(NS, 'list', NS, 'a')", "TypeError: XMPUtils.composeFieldSelector: fieldValue is missing"),
        ("U.composeLanguageSelector(DC, 'title', 'fr\"]')", "RangeError: XMPUtils.composeLanguageSelector: fr\"] is not a language code"),
        ("U.composeLanguageSelector(DC, 'title', '')", "RangeError: XMPUtils.composeLanguageSelector:  is not a language code"),
    ] {
        assert_eq!(error(call), message, "{call}");
    }
    let unregistered = error("U.composeArrayItemPath('http://none/', 'a', 1)");
    assert!(unregistered.starts_with("Error: XMPUtils.composeArrayItemPath: "), "{unregistered}");
    let deep = error("var path = 'thing'; for (var k = 0; k <= 64; k++) path = U.composeStructFieldPath(NS, path, NS, 'a')");
    assert_eq!(deep, "RangeError: XMPUtils.composeStructFieldPath: structName has the most steps a path can have");
}

fn pieces(joined: &str, commas: bool) -> Vec<String> {
    separate(joined, commas).map(|p| p.text()).collect()
}

#[test]
fn separators_split_a_text() {
    for (joined, commas, items) in [
        ("a,b;c\td\r\ne  f g", false, &["a", "b", "c", "d", "e", "f g"][..]),
        ("a, b ; c ", true, &["a, b", "c"]),
        (" ;; , ", false, &[]),
        ("\"a;b\"; 'x ''y'';' ,z", false, &["a;b", "x 'y';", "z"]),
        ("\"\"; ''", false, &["", ""]),
        // A quote nothing closes, or that text follows, is part of an item.
        ("\"a;b", false, &["\"a", "b"]),
        ("\"a\"b;c", false, &["\"a\"b", "c"]),
    ] {
        assert_eq!(pieces(joined, commas), items, "{joined:?}");
    }
    for (separator, plain, with_commas) in [
        ("; ", true, true),
        (",", true, false),
        ("  ", true, true),
        ("\n", true, true),
        (" ", false, false),
        ("", false, false),
        ("; and ", false, false),
    ] {
        assert_eq!((is_separator(separator, false), is_separator(separator, true)), (plain, with_commas), "{separator:?}");
    }
}

#[test]
fn joined_items_separate_into_the_same_items() {
    let items =
        ["plain", "a;b", "c,d", " lead", "trail ", "\"q", "say \"x\"; 'y'", "'q'", "", "two  spaces", "\u{65e5}\u{672c}", "\";\"", "tab\there"];
    for commas in [false, true] {
        for quote in ['"', '\''] {
            for separator in ["; ", ";", "\n", "\t", "  ", " ; ;"] {
                let joint = Joint { separator, quote, commas };
                let len = joint.len(items.into_iter());
                let joined = joint.join(items.into_iter(), len);
                assert_eq!(joined.len(), len, "{joined:?}");
                assert_eq!(pieces(&joined, commas), items, "{joined:?}");
            }
        }
    }
}

#[test]
fn array_items_are_joined_with_the_separator_and_quotes_given() {
    let src = "n.appendArrayItem(DC, 'subject', 0, 'a;b', C.PROP_IS_ARRAY); n.appendArrayItem(DC, 'subject', 0, 'c, d'); n.appendArrayItem(DC, 'subject', 0, 'e');
         [U.catenateArrayItems(n, DC, 'subject'), U.catenateArrayItems(n, DC, 'subject', '\\n', '\\'', COMMAS), U.catenateArrayItems(m, DC, 'title', null, null),
          U.catenateArrayItems(n, DC, 'missing')].join('|')";
    assert_eq!(text(src), "\"a;b\"; \"c, d\"; e|'a;b'\nc, d\ne|Hello; Bonjour|");
    for (call, message) in [
        ("U.catenateArrayItems({}, DC, 'subject')", "TypeError: XMPUtils.catenateArrayItems: xmpObj is not an XMPMeta object"),
        ("U.catenateArrayItems(m, DC, 'format')", "Error: XMPUtils.catenateArrayItems: format is not an array"),
        (
            "U.catenateArrayItems(m, DC, 'subject', ' and ')",
            "RangeError: XMPUtils.catenateArrayItems: separator is not one that separates items again",
        ),
        (
            "U.catenateArrayItems(m, DC, 'subject', ',', '\"', COMMAS)",
            "RangeError: XMPUtils.catenateArrayItems: separator is not one that separates items again",
        ),
        ("U.catenateArrayItems(m, DC, 'subject', ';', '[]')", "RangeError: XMPUtils.catenateArrayItems: quotes is not one double or single quote"),
        ("U.catenateArrayItems(m, DC, 'subject', ';', '\"', '0')", "TypeError: XMPUtils.catenateArrayItems: options is not a number"),
        (
            "n.appendArrayItem(NS, 'list', C.PROP_IS_STRUCT, null, C.PROP_IS_ARRAY); U.catenateArrayItems(n, NS, 'list')",
            "Error: XMPUtils.catenateArrayItems: list has an item that is not a simple value",
        ),
    ] {
        assert_eq!(error(call), message, "{call}");
    }
}

/// What `XMPUtils.separateArrayItems` with `options` makes of the array `one`, `two`.
#[test]
fn separated_items_are_added_or_replace_the_array() {
    for (options, joined, items) in [
        ("0", "two; three", "one; two; three"),
        ("null", "", "one; two"),
        ("REPLACE", "two; three", "two; three"),
        ("REPLACE", "", ""),
        ("COMMAS", "a, b; c", "one; two; \"a, b\"; c"),
        ("EMPTY", "\"\"; three", "one; two; three"),
    ] {
        let src = format!("U.separateArrayItems(m, DC, 'subject', {options}, {joined:?}); U.catenateArrayItems(m, DC, 'subject')");
        assert_eq!(text(&src), items, "{options}, {joined:?}");
    }
    holds("U.separateArrayItems(m, DC, 'subject', REPLACE, ''); m.doesPropertyExist(DC, 'subject') && m.countArrayItems(DC, 'subject') === 0");
    holds("U.separateArrayItems(m, DC, 'subject', EMPTY, '\"\"'); !m.doesPropertyExist(DC, 'subject')");
    holds("U.separateArrayItems(n, DC, 'subject', 0, ''); !n.doesPropertyExist(DC, 'subject')");
    // An item with a qualifier is not added again as a plain one.
    holds(
        "m.setQualifier(DC, 'subject[1]', C.NS_XML, 'lang', 'en'); U.separateArrayItems(m, DC, 'subject', 0, U.catenateArrayItems(m, DC, 'subject'));
         m.countArrayItems(DC, 'subject') === 2 && m.getQualifier(DC, 'subject[1]', C.NS_XML, 'lang').value === 'en'",
    );
    // A repeated text is added once, to a missing array as to an empty one, and replaces the items as it is.
    for (made, options, items) in [("", "0", 2), ("n.setProperty(DC, 'subject', null, C.PROP_IS_ARRAY); ", "0", 2), ("", "REPLACE", 3)] {
        let src = format!("{made}U.separateArrayItems(n, DC, 'subject', {options}, 'a; a; b'); n.countArrayItems(DC, 'subject') === {items}");
        holds(&src);
    }
    // A missing array is made unordered, and an array that is there stays in its form.
    holds("U.separateArrayItems(n, DC, 'subject', 0, 'a; b'); n.getProperty(DC, 'subject').options === C.PROP_IS_ARRAY");
    holds(
        "n.appendArrayItem(DC, 'creator', 0, 'a', C.PROP_IS_ARRAY | C.ARRAY_IS_ORDERED); U.separateArrayItems(n, DC, 'creator', REPLACE, 'b');
         n.getProperty(DC, 'creator').options === (C.PROP_IS_ARRAY | C.ARRAY_IS_ORDERED) && n.getArrayItem(DC, 'creator', 1).value === 'b'",
    );
    // An internal property is changed only with all of them.
    holds(
        "U.separateArrayItems(n, DC, 'relation', 0, 'a'); var left = names(n); U.separateArrayItems(n, DC, 'relation', ALL, 'a'); left === '' && names(n) === 'dc:relation'",
    );
    for (call, message) in [
        ("U.separateArrayItems(m, DC, 'title', 0, 'a')", "Error: XMPUtils.separateArrayItems: title is a language alternative array"),
        ("U.separateArrayItems(m, DC, 'format', ALL, 'a')", "Error: XMPUtils.separateArrayItems: format is not an array"),
        ("U.separateArrayItems(m, DC, 'subject', 0)", "TypeError: XMPUtils.separateArrayItems: concatString is not a string"),
        ("U.separateArrayItems(m, DC, 'subject', 0, '\\u0001')", "Error: XMPUtils.separateArrayItems: the text holds a character XML does not allow"),
    ] {
        assert_eq!(error(call), message, "{call}");
    }
}

#[test]
fn appending_copies_external_properties_and_keeps_old_values() {
    assert_eq!(text("U.appendProperties(m, n); names(n)"), "dc:subject dc:title ex:thing");
    assert_eq!(text("U.appendProperties(m, n, ALL); names(n)"), EVERY_NAME);
    holds("U.appendProperties(m, n, ALL); n.serialize() === m.serialize()");
    holds("var before = m.serialize(); U.appendProperties(m, m, ALL | REPLACE); m.serialize() === before");
    let filled = "n.setStructField(NS, 'thing', NS, 'a', '2'); n.setStructField(NS, 'thing', NS, 'b', '3'); n.setProperty(DC, 'source', 'kept');
        U.separateArrayItems(n, DC, 'subject', 0, 'zero; two'); n.setLocalizedText(DC, 'title', null, 'x-default', 'Hi');";
    let read = "[U.catenateArrayItems(n, DC, 'subject'), U.catenateArrayItems(n, DC, 'title'), n.getProperty(NS, 'thing/ex:a').value,
        n.doesStructFieldExist(NS, 'thing', NS, 'b'), n.getProperty(DC, 'source').value].join('|')";
    assert_eq!(text(&format!("{filled} U.appendProperties(m, n); {read}")), "zero; two; one|Hi; Bonjour|2|true|kept");
    assert_eq!(text(&format!("{filled} U.appendProperties(m, n, REPLACE); {read}")), "one; two|Hello; Bonjour|1|false|kept");
}

#[test]
fn an_empty_value_deletes_only_with_its_option() {
    let src = "n.setProperty(DC, 'source', ''); m.setProperty(DC, 'source', 'x'); U.appendProperties(n, m";
    assert_eq!(text(&format!("{src}); m.getProperty(DC, 'source').value")), "x");
    assert_eq!(text(&format!("{src}, REPLACE); m.getProperty(DC, 'source').value")), "");
    holds(&format!("{src}, EMPTY); !m.doesPropertyExist(DC, 'source')"));
    // Also through a path to another property.
    holds(
        "n.setStructField(NS, 'thing', NS, 'a', ''); n.setStructField(NS, 'thing', NS, 'b', '3'); m.setStructField(NS, 'copy', NS, 'a', '1');
         U.duplicateSubtree(n, m, NS, 'thing', NS, 'copy', EMPTY); !m.doesPropertyExist(NS, 'copy/ex:a') && m.getProperty(NS, 'copy/ex:b').value === '3'",
    );
    // An item is compared without its empty parts, so a second call adds nothing.
    holds(
        "n.appendArrayItem(NS, 'list', C.PROP_IS_STRUCT, null, C.PROP_IS_ARRAY); n.setStructField(NS, 'list[1]', NS, 'a', '1'); n.setStructField(NS, 'list[1]', NS, 'b', '');
         U.appendProperties(n, m, EMPTY); U.appendProperties(n, m, EMPTY); m.countArrayItems(NS, 'list') === 1 && !m.doesPropertyExist(NS, 'list[1]/ex:b')",
    );
    // At every depth, and an empty value is not added.
    holds(
        "n.setStructField(NS, 'thing', NS, 'a', ''); n.setStructField(NS, 'thing', NS, 'b', '3'); n.setStructField(NS, 'thing', NS, 'c', ''); n.setProperty(DC, 'type', '');
         U.appendProperties(n, m, EMPTY); !m.doesPropertyExist(NS, 'thing/ex:a') && m.getProperty(NS, 'thing/ex:b').value === '3' &&
         !m.doesPropertyExist(NS, 'thing/ex:c') && !m.doesPropertyExist(DC, 'type')",
    );
}

/// An empty field or language deletes the one of its name, and the value it was in only when nothing
/// else is left there.
#[test]
fn an_empty_part_deletes_only_the_part_of_its_name() {
    let fields = "n.setStructField(NS, 'thing', NS, 'a', ''); m.setStructField(NS, 'copy', NS, 'a', '1');";
    for (call, name) in [("U.appendProperties(n, m, EMPTY)", "thing"), ("U.duplicateSubtree(n, m, NS, 'thing', NS, 'copy', EMPTY)", "copy")] {
        let kept = format!("m.setStructField(NS, '{name}', NS, 'b', '2'); {call}; !m.doesPropertyExist(NS, '{name}/ex:a')");
        holds(&format!("{fields} {kept} && m.getProperty(NS, '{name}/ex:b').value === '2'"));
        holds(&format!("{fields} {call}; !m.doesPropertyExist(NS, '{name}')"));
        // A value that is replaced goes as a whole.
        let replaced = call.replace("EMPTY", "EMPTY | REPLACE");
        holds(&format!("{fields} m.setStructField(NS, '{name}', NS, 'b', '2'); {replaced}; !m.doesPropertyExist(NS, '{name}')"));
    }
    holds("n.setStructField(NS, 'thing', NS, 'a', ''); U.duplicateSubtree(n, m, NS, 'thing', NS, 'copy', EMPTY); !m.doesPropertyExist(NS, 'copy')");
    let language = "n.setLocalizedText(DC, 'title', null, 'x-default', '');";
    assert_eq!(text(&format!("{language} U.appendProperties(n, m, EMPTY); U.catenateArrayItems(m, DC, 'title')")), "Bonjour");
    assert_eq!(text(&format!("{language} U.duplicateSubtree(n, m, DC, 'title', DC, null, EMPTY); U.catenateArrayItems(m, DC, 'title')")), "Bonjour");
    // An empty item of another array names nothing.
    let item = "n.appendArrayItem(DC, 'subject', 0, '', C.PROP_IS_ARRAY); U.appendProperties(n, m, EMPTY);";
    assert_eq!(text(&format!("{item} U.catenateArrayItems(m, DC, 'subject')")), "one; two");
}

/// Two items with the same fields are the same in any order of the fields.
#[test]
fn an_item_is_found_whatever_the_order_of_its_fields() {
    let lists = "var list = function (x, name, fields) {
            x.appendArrayItem(NS, name, C.PROP_IS_STRUCT, null, C.PROP_IS_ARRAY);
            for (var k = 0; k < fields.length; k++) x.setStructField(NS, name + '[last()]', NS, fields[k], fields[k] + '1');
        };
        list(n, 'list', ['a', 'b']); list(m, 'list', ['b', 'a']); list(m, 'copy', ['b', 'a']);";
    for (call, name) in [("U.appendProperties(n, m)", "list"), ("U.duplicateSubtree(n, m, NS, 'list', NS, 'copy')", "copy")] {
        holds(&format!("{lists} {call}; m.countArrayItems(NS, '{name}') === 1"));
        holds(&format!("{lists} list(n, 'list', ['a', 'c']); {call}; m.countArrayItems(NS, '{name}') === 2"));
    }
    // The same goes for the items of an unordered array in an item, and not for those of an ordered one.
    let leaf = |text: &str| Tree::leaf(text.into(), false);
    for (form, same) in [(Form::Bag, true), (Form::Seq, false)] {
        let holder = |texts: [&str; 2]| Tree::array(Form::Bag, vec![Tree::array(form, texts.map(leaf).into())]);
        let mut old = holder(["x", "y"]);
        let merged = merge(&mut old, holder(["y", "x"]), How::default());
        assert_eq!(merged, if same { Merged::Same } else { Merged::Changed }, "{form:?}");
    }
}

/// The properties a call copies before it throws are not kept.
#[test]
fn a_copy_that_throws_changes_nothing() {
    let src = "n.setStructField(NS, 'thing', NS, 'b', '3'); XMPMeta.deleteNamespace(NS); var threw = false;
        try { U.appendProperties(m, n); } catch (e) { threw = true; } threw && !n.doesPropertyExist(DC, 'title') && !n.doesPropertyExist(DC, 'subject')";
    holds(src);
    for (call, message) in [
        ("U.appendProperties(m)", "TypeError: XMPUtils.appendProperties: dest is not an XMPMeta object"),
        ("U.appendProperties('x', m)", "TypeError: XMPUtils.appendProperties: source is not an XMPMeta object"),
        ("U.appendProperties(m, n, true)", "TypeError: XMPUtils.appendProperties: options is not a number"),
    ] {
        assert_eq!(error(call), message, "{call}");
    }
    let bit = error("U.appendProperties(m, n, C.REMOVE_ALL_PROPERTIES)");
    assert_eq!(bit, "RangeError: XMPUtils.appendProperties: the value 0x10 is not available yet");
}

#[test]
fn a_subtree_is_copied_to_a_path() {
    holds("U.duplicateSubtree(m, n, DC, 'title', DC); names(n) === 'dc:title' && n.getLocalizedText(DC, 'title', null, 'fr-FR').value === 'Bonjour'");
    holds("U.duplicateSubtree(m, n, NS, 'thing', NS, 'copy'); names(n) === 'ex:copy' && n.getStructField(NS, 'copy', NS, 'a').value === '1'");
    holds("U.duplicateSubtree(m, n, DC, 'subject[2]', DC, 'source'); n.getProperty(DC, 'source').value === 'two'");
    // The destination root left out is the source root in the other namespace.
    holds("U.duplicateSubtree(m, n, NS, 'ex:thing/ex:a', DC); names(n) === 'dc:thing' && n.getStructField(DC, 'thing', NS, 'a').value === '1'");
    holds("U.duplicateSubtree(m, m, DC, 'subject', NS, 'thing/ex:list'); U.catenateArrayItems(m, NS, 'thing/ex:list') === 'one; two'");
    // A value that is there is kept without the option.
    holds("U.duplicateSubtree(m, m, DC, 'subject[1]', DC, 'subject[2]'); U.catenateArrayItems(m, DC, 'subject') === 'one; two'");
    holds("U.duplicateSubtree(m, m, DC, 'subject[1]', DC, 'subject[2]', REPLACE); U.catenateArrayItems(m, DC, 'subject') === 'one; one'");
    // The item of a language alternative stays in its language.
    holds("U.duplicateSubtree(m, m, NS, 'thing/ex:a', DC, 'title[2]', REPLACE); m.getLocalizedText(DC, 'title', null, 'fr-FR').value === '1'");
    holds(
        "U.duplicateSubtree(m, m, DC, 'title[@xml:lang=\"x-default\"]', DC, 'title[@xml:lang=\"fr-FR\"]', REPLACE);
         m.getProperty(DC, 'title[@xml:lang=\"fr-FR\"]').value === 'Hello' && m.countArrayItems(DC, 'title') === 2",
    );
    holds(
        "XMPMeta.registerAlias(NS, 'heading', DC, 'title', C.ALIAS_TO_ALT_TEXT); U.duplicateSubtree(m, n, DC, 'title[2]', NS, 'heading');
         n.getProperty(NS, 'heading').value === 'Bonjour' && n.getProperty(DC, 'title[@xml:lang=\"x-default\"]').value === 'Bonjour'",
    );
    // An internal property is copied only with all of them, and an empty value deletes with its option.
    holds(
        "U.duplicateSubtree(m, n, DC, 'format', NS, 'kind'); var left = names(n); U.duplicateSubtree(m, n, DC, 'format', NS, 'kind', ALL); left === '' && names(n) === 'ex:kind'",
    );
    // Also when its parts cannot be reached.
    holds(
        "var kept = new XMPMeta(m.serialize().replace('<dc:format>', '<dc:relation rdf:parseType=\"Literal\"><dc:b>x</dc:b></dc:relation><dc:format>'));
         U.duplicateSubtree(kept, n, DC, 'relation[1]', DC); kept.doesPropertyExist(DC, 'relation') && names(n) === ''",
    );
    holds(
        "n.setProperty(DC, 'source', ''); U.duplicateSubtree(n, m, DC, 'source', NS, 'thing/ex:a', EMPTY); !m.doesStructFieldExist(NS, 'thing', NS, 'a')",
    );
    for (call, message) in [
        ("U.duplicateSubtree(m, n, DC, 'missing', DC)", "Error: XMPUtils.duplicateSubtree: missing does not exist"),
        ("U.duplicateSubtree(m, n, DC, 'subject[9]', DC, 'source')", "Error: XMPUtils.duplicateSubtree: subject[9] does not exist"),
        // An internal property is left out only when it is there.
        ("U.duplicateSubtree(n, m, DC, 'format', DC)", "Error: XMPUtils.duplicateSubtree: format does not exist"),
        ("U.duplicateSubtree(m, n, DC, 'format/?ex:q', DC)", "Error: XMPUtils.duplicateSubtree: format/?ex:q does not exist"),
        ("U.duplicateSubtree(m, n, DC, 'title')", "TypeError: XMPUtils.duplicateSubtree: destNS is not a string"),
        ("U.duplicateSubtree(m, n, DC, 'title', DC, 5)", "TypeError: XMPUtils.duplicateSubtree: destRoot is not a string"),
    ] {
        assert_eq!(error(call), message, "{call}");
    }
}

#[test]
fn removing_takes_the_external_properties_unless_all_are_named() {
    for (call, left) in [
        ("U.removeProperties(m)", "dc:format xmp:CreatorTool"),
        ("U.removeProperties(m, null, null, C.REMOVE_ALL_PROPERTIES)", ""),
        ("U.removeProperties(m, DC)", "dc:format ex:thing xmp:CreatorTool"),
        ("U.removeProperties(m, DC, null, C.REMOVE_ALL_PROPERTIES)", "ex:thing xmp:CreatorTool"),
        ("U.removeProperties(m, DC, 'format')", EVERY_NAME),
        ("U.removeProperties(m, DC, 'format', C.REMOVE_ALL_PROPERTIES)", "dc:subject dc:title ex:thing xmp:CreatorTool"),
        ("U.removeProperties(m, DC, 'title')", "dc:format dc:subject ex:thing xmp:CreatorTool"),
        ("U.removeProperties(m, DC, 'missing')", EVERY_NAME),
    ] {
        assert_eq!(text(&format!("{call}; names(m)")), left, "{call}");
    }
    assert_eq!(error("U.removeProperties(m, null, 'title')"), "Error: XMPUtils.removeProperties: a property name needs a namespace");
    assert_eq!(error("U.removeProperties(m, DC, '')"), "Error: XMPUtils.removeProperties:  is not a valid property name");
    assert_eq!(error("U.removeProperties(m, DC, 3)"), "TypeError: XMPUtils.removeProperties: propName is not a string");
}

#[test]
fn removing_follows_aliases_only_with_the_option() {
    let whole = "XMPMeta.registerAlias(NS, 'words', DC, 'subject', C.ALIAS_TO_SIMPLE_PROP); U.removeProperties(m, NS";
    assert_eq!(text(&format!("{whole}); names(m)")), "dc:format dc:subject dc:title xmp:CreatorTool");
    assert_eq!(text(&format!("{whole}, null, C.REMOVE_INCLUDE_ALIASES); names(m)")), "dc:format dc:title xmp:CreatorTool");
    assert_eq!(text(&format!("{whole}, 'words'); names(m)")), "dc:format dc:title ex:thing xmp:CreatorTool");
    let item = "XMPMeta.registerAlias(NS, 'word', DC, 'subject', C.ALIAS_TO_ARRAY); U.removeProperties(m, NS, null, C.REMOVE_INCLUDE_ALIASES);";
    assert_eq!(text(&format!("{item} U.catenateArrayItems(m, DC, 'subject')")), "two");
    // A property without the item is left, and the others are removed.
    holds(&format!(
        "m.setProperty(DC, 'source', 'x'); {} m.getProperty(DC, 'source').value === 'x' && names(m).indexOf('ex:') === -1",
        item.replace("'subject'", "'source'")
    ));
    let heading =
        "XMPMeta.registerAlias(NS, 'heading', DC, 'title', C.ALIAS_TO_ALT_TEXT); U.removeProperties(m, NS, null, C.REMOVE_INCLUDE_ALIASES);";
    assert_eq!(text(&format!("{heading} U.catenateArrayItems(m, DC, 'title')")), "Bonjour");
    // An alias of an internal property needs both options.
    let internal =
        "XMPMeta.registerAlias(NS, 'kind', DC, 'format', C.ALIAS_TO_SIMPLE_PROP); U.removeProperties(m, NS, null, C.REMOVE_INCLUDE_ALIASES";
    holds(&format!("{internal}); m.doesPropertyExist(DC, 'format')"));
    holds(&format!("{internal} | C.REMOVE_ALL_PROPERTIES); !m.doesPropertyExist(DC, 'format')"));
}

#[test]
fn internal_properties_are_those_an_application_sets() {
    const DM: &str = "http://ns.adobe.com/xmp/1.0/DynamicMedia/"; // brand-ok: the XMP namespace the files use
    for (ns, name, internal) in [
        (xmp::DC, "format", true),
        (xmp::DC, "title", false),
        (xmp::XMP, "ModifyDate", true),
        (xmp::XMP, "Rating", false),
        (xmp::XMP_RIGHTS, "Marked", false),
        (xmp::PDF, "Producer", true),
        (xmp::PDF, "Keywords", false),
        (DM, "duration", true),
        (DM, "artist", false),
        ("http://cipa.jp/exif/1.0/", "LensModel", true),
        ("http://example.com/ns/", "format", false),
    ] {
        assert_eq!(is_internal(ns, name), internal, "{ns} {name}");
    }
}

/// Values of different kinds are never mixed.
#[test]
fn merging_keeps_a_value_of_another_kind() {
    let leaf = |text: &str| Tree::leaf(text.into(), false);
    let list = Tree::array(Form::Bag, vec![leaf("a")]);
    let fields = Tree { quals: Vec::new(), data: Data::Struct(vec![Field { ns: "u:".into(), name: "a".into(), tree: leaf("1") }]) };
    let kinds = [leaf("x"), list, fields];
    for (o, old) in kinds.iter().enumerate() {
        for (n, new) in kinds.iter().enumerate() {
            let mut kept = old.clone();
            assert_eq!(merge(&mut kept, new.clone(), How::default()), Merged::Same, "{old:?} {new:?}");
            assert_eq!(&kept, old);
            let changed = if o == n { Merged::Same } else { Merged::Changed };
            assert_eq!(merge(&mut kept, new.clone(), How { replace: true, delete_empty: false }), changed, "{old:?} {new:?}");
            assert_eq!(&kept, new);
        }
    }
}

/// Fuel and room are taken before a text is composed, joined or separated or a property is copied.
#[test]
fn the_functions_take_fuel_and_room_before_they_make_anything() {
    let mut realm = realm();
    let src = setup(
        "var big = new Array(2001).join(new Array(501).join('x') + ';'), wide = new Array(1000001).join('y');
         m.deleteProperty(DC, 'title'); m.deleteProperty(NS, 'thing'); U.separateArrayItems(m, DC, 'subject', REPLACE, big); 0",
    );
    realm.run(&format!("new ExternalObject('lib:AdobeXMPScript'); {src}")).unwrap();
    for call in [
        "U.appendProperties(m, n)",
        "U.duplicateSubtree(m, n, DC, 'subject', DC)",
        "U.duplicateSubtree(m, n, DC, 'subject', NS, 'thing/ex:list')",
        "U.catenateArrayItems(m, DC, 'subject')",
        "U.separateArrayItems(n, DC, 'subject', 0, big)",
        "U.composeFieldSelector(NS, 'list', NS, 'a', wide)",
    ] {
        for kind in [LimitKind::Fuel, LimitKind::Heap] {
            realm.set_limits(Limits::default());
            realm.run("n = new XMPMeta(); 0").unwrap();
            realm.interp().collect_for_room();
            let baseline = realm.interp().settled_heap_bytes();
            realm.set_limits(match kind {
                LimitKind::Fuel => Limits { fuel: 500, ..Limits::default() },
                _ => Limits { heap_bytes: baseline + (256 << 10), ..Limits::default() },
            });
            MADE.with(|made| made.set(0));
            let result = realm.run(&format!("{call}; 0"));
            assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(kind)), "{call}: {result:?}");
            assert_eq!(MADE.with(std::cell::Cell::get), 0, "{call}, {kind:?}");
        }
        realm.set_limits(Limits::default());
        assert_eq!(realm.run(&format!("{call}; 0")).ok(), Some(JsValue::Number(0.0)), "{call}");
        assert!(MADE.with(std::cell::Cell::get) > 0, "{call}");
    }
}

/// An array of simple texts can have more items than a value read by part.
#[test]
fn an_array_with_more_items_than_can_be_read_by_part_is_separated_and_kept() {
    let src = "var fill = function (x) { var texts = []; for (var k = 0; k < 40000; k++) texts.push(x + k); U.separateArrayItems(n, DC, 'subject', 0, texts.join(';')); };
        fill('i'); fill('j'); fill('i'); var counts = [n.countArrayItems(DC, 'subject')];
        U.appendProperties(m, n); counts.push(n.countArrayItems(DC, 'subject'), n.doesPropertyExist(DC, 'title'));
        U.duplicateSubtree(n, m, DC, 'subject[79999]', DC, 'source'); counts.push(m.getProperty(DC, 'source').value);
        m.setStructField(NS, 'blank', NS, 'a', ''); U.duplicateSubtree(m, n, NS, 'blank', DC, 'subject', EMPTY); counts.push(n.countArrayItems(DC, 'subject'));
        U.separateArrayItems(n, DC, 'subject', REPLACE, 'a; b'); counts.push(U.catenateArrayItems(n, DC, 'subject')); counts.join('|')";
    assert_eq!(text(src), "80000|80000|true|j39998|80000|a; b");
}

/// More items than a value can hold are refused before any is made.
#[test]
fn too_many_separated_items_are_refused() {
    let mut realm = realm();
    MADE.with(|made| made.set(0));
    let src = setup(
        "var name; try { U.separateArrayItems(n, DC, 'subject', 0, new Array(65538).join('a;')); } catch (e) { name = e.name; } name + '|' + names(n)",
    );
    let result = realm.run(&format!("new ExternalObject('lib:AdobeXMPScript'); {src}"));
    assert_eq!(result.ok(), Some(JsValue::String("RangeError|".into())));
    assert_eq!(MADE.with(std::cell::Cell::get), 0);
    // Empty items that would be dropped count, and the array stays.
    let src = "var name; try { U.separateArrayItems(m, DC, 'subject', EMPTY, new Array(65537).join('\"\";')); } catch (e) { name = e.name; }
        name + '|' + U.catenateArrayItems(m, DC, 'subject')";
    assert_eq!(text(src), "RangeError|one; two");
}
