//! The members of `XMPMeta` that reach inside a value: structure fields, qualifiers, iterators,
//! aliases, sorting, and packets as bytes.

use super::{realm, run, string, thrown, truth};
use crate::xmp::alias::{Alias, AliasForm, Aliases, Refused};
use crate::xmp::tree::Tree;
use crate::xmp::{self, Form, Registry, Step, Value, XmpError};
use crate::{JsValue, LimitKind, Limits, RunErrorKind};

/// `m` is empty metadata, and `NS` a registered namespace with the prefix `ex`.
const SETUP: &str = "var DC = XMPConst.NS_DC, NS = 'http://example.com/ns/'; XMPMeta.registerNamespace(NS, 'ex'); var m = new XMPMeta();
    var walk = function (options, ns, name) {
        var it = m.iterator(options, ns, name), paths = [], p;
        while ((p = it.next()) !== null) paths.push(p.path);
        return paths.join(' ');
    };
";

fn text(src: &str) -> String {
    string(&format!("{SETUP}{src}"))
}

fn error(src: &str) -> String {
    thrown(&format!("{SETUP}{src}"))
}

fn holds(src: &str) {
    truth(&format!("{SETUP}{src}"));
}

/// What `read(m)` gives, in the metadata `src` makes and again in the packet it serializes to.
fn read_twice(src: &str, read: &str) -> [String; 2] {
    let both = text(&format!("{src}; function read(m) {{ return {read}; }} read(m) + '\\n' + read(new XMPMeta(m.serialize()))"));
    let (before, after) = both.split_once('\n').unwrap();
    [before.to_string(), after.to_string()]
}

#[test]
fn structure_fields_are_set_read_and_deleted() {
    let read = read_twice(
        "m.setStructField(NS, 'thing', NS, 'a', '1'); m.setStructField(NS, 'thing', NS, 'ex:b', '2'); m.setStructField(NS, 'thing/ex:inner', NS, 'c', '3')",
        "[m.getProperty(NS, 'thing').options, m.getStructField(NS, 'thing', NS, 'a').value, m.getStructField(NS, 'thing', NS, 'b').path,
          m.getProperty(NS, 'thing/ex:inner/ex:c').value, m.getStructField(NS, 'thing', NS, 'none'),
          m.doesStructFieldExist(NS, 'thing', NS, 'inner'), m.doesStructFieldExist(NS, 'thing', NS, 'none')].join('|')",
    );
    assert_eq!(read, ["256|1|thing/ex:b|3||true|false"; 2]);
    holds(
        "m.setStructField(NS, 'thing', NS, 'a', '1'); m.setStructField(NS, 'thing', NS, 'b', '2');
         m.deleteStructField(NS, 'thing', NS, 'a'); m.deleteStructField(NS, 'thing', NS, 'a'); m.deleteStructField(NS, 'none', NS, 'a');
         !m.doesStructFieldExist(NS, 'thing', NS, 'a') && m.doesStructFieldExist(NS, 'thing', NS, 'b') && !m.doesPropertyExist(NS, 'none')",
    );
}

#[test]
fn qualifiers_are_set_read_and_deleted() {
    let read = read_twice(
        "m.setProperty(NS, 'p', 'v'); m.setQualifier(NS, 'p', NS, 'q', 'w'); m.setQualifier(NS, 'p', XMPConst.NS_XML, 'lang', 'en')",
        "[m.getProperty(NS, 'p').value, m.getProperty(NS, 'p').options, m.getQualifier(NS, 'p', NS, 'q').value, m.getQualifier(NS, 'p', NS, 'q').path,
          m.getQualifier(NS, 'p', NS, 'q').options, m.getProperty(NS, 'p/@xml:lang').value, m.getQualifier(NS, 'p', NS, 'none')].join('|')",
    );
    assert_eq!(read, ["v|80|w|p/?ex:q|32|en|"; 2]);
    // A new text keeps the qualifiers.
    let deleted = "m.setProperty(NS, 'p', 'v'); m.setQualifier(NS, 'p', NS, 'q', 'w'); m.setProperty(NS, 'p', 'v2');
        var kept = [m.getProperty(NS, 'p').value, m.doesQualifierExist(NS, 'p', NS, 'q')];
        m.deleteQualifier(NS, 'p', NS, 'q'); m.deleteQualifier(NS, 'p', NS, 'q');
        kept.concat(m.doesQualifierExist(NS, 'p', NS, 'q'), m.getProperty(NS, 'p').options, m.getProperty(NS, 'p').value).join('|')";
    assert_eq!(text(deleted), "v2|true|false|0|v2");
}

#[test]
fn an_array_item_takes_a_qualifier() {
    let read = read_twice(
        "m.appendArrayItem(NS, 'list', 0, 'x', XMPConst.PROP_IS_ARRAY); m.appendArrayItem(NS, 'list', 'y'); m.setQualifier(NS, 'list[1]', NS, 'q', 'w');
         m.appendArrayItem(NS, 'list', 'z'); m.deleteArrayItem(NS, 'list', 2)",
        "[m.countArrayItems(NS, 'list'), m.getArrayItem(NS, 'list', 1).options, m.getQualifier(NS, 'list[1]', NS, 'q').value, m.getProperty(NS, 'list').options,
          m.getArrayItem(NS, 'list', XMPConst.ARRAY_LAST_ITEM).path, m.getProperty(NS, 'list[last()]').value].join('|')",
    );
    assert_eq!(read, ["2|16|w|512|list[2]|z"; 2]);
}

#[test]
fn arrays_of_structures_are_built_and_searched() {
    let read = read_twice(
        "function add(k, v) {
             m.appendArrayItem(NS, 'list', XMPConst.PROP_IS_STRUCT, null, XMPConst.PROP_IS_ARRAY);
             m.setStructField(NS, 'list[last()]', NS, 'k', k); m.setStructField(NS, 'list[last()]', NS, 'v', v);
         }
         add('a', 'one'); add('b', 'two')",
        r#"[m.countArrayItems(NS, 'list'), m.getProperty(NS, 'list[ex:k="b"]/ex:v').value, m.doesPropertyExist(NS, "list[ex:k='c']"),
            m.getArrayItem(NS, 'list', -1).path, m.getProperty(NS, 'list').options].join('|')"#,
    );
    assert_eq!(read, ["2|two|false|list[2]|512"; 2]);
}

#[test]
fn a_language_selects_an_array_item() {
    let selected = r#"m.setLocalizedText(NS, 't', null, 'x-default', 'Hello'); m.setLocalizedText(NS, 't', null, 'fr', 'Bonjour');
        m.setProperty(NS, 't[?xml:lang="FR"]', 'Salut'); var p = m.getProperty(NS, 't[@xml:lang="fr"]');
        [p.value, p.locale, p.options, m.getLocalizedText(NS, 't', null, 'fr').value, m.getLocalizedText(NS, 't', null, 'x-default').value].join('|')"#;
    assert_eq!(text(selected), "Salut|fr|80|Salut|Hello");
    // The array may be inside a structure.
    let nested = "m.setLocalizedText(NS, 's/ex:t', null, 'fr', 'Bonjour');
        [m.getLocalizedText(NS, 's/ex:t', null, 'fr').value, m.countArrayItems(NS, 's/ex:t'), m.getProperty(NS, 's').options].join('|')";
    assert_eq!(text(nested), "Bonjour|2|256");
}

/// Three items, of which the last two have the same qualifier and the last one has another.
const QUALIFIED: &str =
    "m.appendArrayItem(NS, 'list', 0, 'a', XMPConst.PROP_IS_ARRAY); m.appendArrayItem(NS, 'list', 'b'); m.appendArrayItem(NS, 'list', 'c');
    m.setQualifier(NS, 'list[2]', NS, 'q', 'w'); m.setQualifier(NS, 'list[3]', NS, 'q', 'w'); m.setQualifier(NS, 'list[3]', NS, 'r', 'W');";

/// The first item with the qualifier and the text is the one selected. Case counts.
#[test]
fn a_qualifier_selects_an_array_item() {
    let read = read_twice(
        QUALIFIED,
        r#"[m.getProperty(NS, 'list[?ex:q="w"]').value, m.getProperty(NS, "list[@ex:q='w']").value, m.getProperty(NS, 'list[?ex:r="W"]').value,
            m.getProperty(NS, 'list[?ex:q="W"]'), m.getProperty(NS, 'list[?ex:none="w"]'), m.doesPropertyExist(NS, 'list[?ex:q="x"]'),
            m.getProperty(NS, 'list[?ex:q="w"]').path, m.getQualifier(NS, 'list[?ex:r="W"]', NS, 'q').value, m.getProperty(NS, 'list[?ex:q="w"]/?ex:q').value].join('|')"#,
    );
    assert_eq!(read, [r#"b|b|c|||false|list[?ex:q="w"]|w|w"#; 2]);
}

#[test]
fn an_item_selected_by_a_qualifier_is_changed_counted_and_deleted() {
    let changed = text(&format!(
        r#"{QUALIFIED} m.setProperty(NS, 'list[?ex:q="w"]', 'B'); m.setQualifier(NS, 'list[?ex:r="W"]', NS, 's', 'z');
           m.appendArrayItem(NS, 'list', XMPConst.PROP_IS_ARRAY, null, XMPConst.PROP_IS_ARRAY); m.setQualifier(NS, 'list[4]', NS, 'q', 'in');
           m.appendArrayItem(NS, 'list[?ex:q="in"]', 'x'); m.appendArrayItem(NS, 'list[?ex:q="in"]', 'y');
           var out = [m.getProperty(NS, 'list[2]').value, m.getQualifier(NS, 'list[2]', NS, 'q').value, m.getProperty(NS, 'list[3]/?ex:s').value,
               m.countArrayItems(NS, 'list[?ex:q="in"]'), m.getArrayItem(NS, 'list[?ex:q="in"]', 2).value, m.countArrayItems(NS, 'list[?ex:q="none"]')];
           m.deleteProperty(NS, 'list[?ex:q="none"]'); out.push(m.countArrayItems(NS, 'list'));
           m.deleteProperty(NS, 'list[?ex:q="w"]'); out.push(m.countArrayItems(NS, 'list'), m.getProperty(NS, 'list[?ex:q="w"]').value);
           out.join('|')"#
    ));
    assert_eq!(changed, "B|w|z|2|y|0|4|3|c");
}

/// The text of a selector can hold brackets, slashes and quotes, and an iterator gives the selector whole.
#[test]
fn the_text_of_a_selector_is_quoted() {
    let quoted = text(&format!(
        r#"{QUALIFIED} m.setQualifier(NS, 'list[1]', NS, 'q', 'say "hi"/[x]'); var path = 'list[?ex:q="say ""hi""/[x]"]';
           [m.getProperty(NS, path).value, m.getProperty(NS, "list[?ex:q='say \"hi\"/[x]']").value, walk(0, NS, path),
            walk(XMPConst.ITERATOR_JUST_LEAFNAMES, NS, path)].join('|')"#
    ));
    assert_eq!(quoted, r#"a|a|ex:list[?ex:q="say ""hi""/[x]"] ex:list[?ex:q="say ""hi""/[x]"]/?ex:q|[?ex:q="say ""hi""/[x]"] ?ex:q"#);
}

#[test]
fn a_malformed_selector_throws() {
    for path in [
        r#"list[?ex:q]"#,
        r#"list[?ex:q=w]"#,
        r#"list[?ex:q="w]"#,
        r#"list[?ex:q="w""#,
        r#"list[?ex:q="w"]x"#,
        r#"list[?ex:q ="w"]"#,
        r#"list[?ex:1="w"]"#,
        r#"list[??ex:q="w"]"#,
        r#"list[?q="w"]"#,
        r#"list[?="w"]"#,
        // A prefix that is not registered, and names no field or qualifier has.
        r#"list[?none:q="w"]"#,
        r#"list[?rdf:value="w"]"#,
        r#"list[?xml:base="w"]"#,
        r#"list[rdf:value="w"]"#,
        r#"list[xml:lang="fr"]"#,
    ] {
        assert_eq!(
            error(&format!("{QUALIFIED} m.getProperty(NS, {path:?})")),
            format!("Error: XMPMeta.getProperty: {path} is not a valid property name")
        );
    }
}

/// Following a path compares a selector with each item once, up to the first that matches.
#[test]
fn a_selector_looks_at_each_item_once() {
    let mut realm = realm();
    let items: String = (0..1000).map(|n| format!("<rdf:li ex:q='n{n}'>v</rdf:li>")).collect();
    let fields: String = (0..1000).map(|n| format!("<rdf:li rdf:parseType='Resource'><ex:k>n{n}</ex:k></rdf:li>")).collect();
    let packet = format!(
        "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:ex='http://example.com/ns/'>\
         <ex:list><rdf:Bag>{items}</rdf:Bag></ex:list><ex:things><rdf:Bag>{fields}</rdf:Bag></ex:things></rdf:Description></rdf:RDF>"
    );
    realm.run(&format!("new ExternalObject('lib:AdobeXMPScript'); {SETUP} m = new XMPMeta({packet:?}); 0")).unwrap();
    let looked = || crate::xmp::tree::ITEMS_SELECTED_FROM.with(std::cell::Cell::get);
    for (call, count) in [
        (r#"m.getProperty(NS, 'list[?ex:q="n0"]').value === 'v'"#, 1),
        (r#"m.getProperty(NS, 'list[?ex:q="n999"]').value === 'v'"#, 1000),
        (r#"m.getProperty(NS, 'list[?ex:q="none"]') === undefined"#, 1000),
        (r#"m.getProperty(NS, 'things[ex:k="n999"]/ex:k').value === 'n999'"#, 1000),
        (r#"m.iterator(0, NS, 'list[?ex:q="n999"]').next().value === 'v'"#, 1000),
        (r#"m.setProperty(NS, 'list[?ex:q="n999"]', 'x') === undefined"#, 1000),
        (r#"m.setQualifier(NS, 'list[?ex:q="n999"]', NS, 'r', 'y') === undefined"#, 1000),
        (r#"m.deleteProperty(NS, 'list[?ex:q="n999"]') === undefined"#, 1000),
    ] {
        let before = looked();
        assert_eq!(realm.run(call).unwrap(), JsValue::Bool(true), "{call}");
        assert_eq!(looked() - before, count, "{call}");
    }
}

/// A selector's namespace is compared with that of each item, which takes fuel before the value is read.
#[test]
fn a_selector_takes_fuel_for_the_names_it_compares() {
    let long = format!("http://long/{}/", "u".repeat(1000));
    let packet = format!(
        "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:ex='http://example.com/ns/' xmlns:w='{long}'>\
         <ex:list><rdf:Bag>{}</rdf:Bag></ex:list></rdf:Description></rdf:RDF>",
        "<rdf:li w:q='v'>v</rdf:li>".repeat(10_000)
    );
    let meta = xmp::parse(&packet, &mut Registry::default()).unwrap();
    let prop = &meta.props[0];
    let plain = Tree::cost(&prop.value).unwrap().lookups;
    assert_eq!(Tree::cost_to(&prop.value, &[]).unwrap().lookups, plain);
    let names = |step: Step| Tree::cost_to(&prop.value, &[step]).unwrap().lookups - plain;
    let (ns, name, text) = (long, "q".to_string(), "none".to_string());
    let selected = names(Step::WhereQual { ns: ns.clone(), name: name.clone(), text: text.clone() });
    assert!(selected >= 10_000 * 1000, "{selected}");
    // Each kind of step that compares a name takes the same, and the others take nothing.
    assert_eq!(names(Step::Where { ns: ns.clone(), name: name.clone(), text }), selected);
    assert_eq!(names(Step::Field { ns: ns.clone(), name: name.clone() }), selected);
    assert_eq!(names(Step::Qual { ns, name }), selected);
    assert_eq!(names(Step::Item(1)), 0);
    assert_eq!(names(Step::Lang("fr".into())), 0);
    // Fuel for reading the value, for the copy an iterator makes of it and for half of the names.
    let fuel = (prop.heap_bytes() as u64 * (64 + 2) + plain + selected / 2) / 256;
    let mut realm = realm();
    realm.run(&format!("new ExternalObject('lib:AdobeXMPScript'); {SETUP} m = new XMPMeta({packet:?}); 0")).unwrap();
    realm.set_limits(Limits { fuel, ..Limits::default() });
    let reads = || crate::xmp::tree::VALUE_READS.with(std::cell::Cell::get);
    for (short, long) in [
        (r#"m.getProperty(NS, 'list[?ex:q="none"]') === undefined"#, r#"m.getProperty(NS, 'list[?w:q="none"]') === undefined"#),
        (r#"m.iterator(0, NS, 'list[?ex:q="none"]').next() === null"#, r#"m.iterator(0, NS, 'list[?w:q="none"]').next() === null"#),
    ] {
        let before = reads();
        assert_eq!(realm.run(short).unwrap(), JsValue::Bool(true), "{short}");
        assert_eq!(reads() - before, 1, "{short}");
        let before = reads();
        let result = realm.run(long);
        assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Fuel)), "{long}: {result:?}");
        assert_eq!(reads() - before, 0, "{long}: the value was read");
    }
}

#[test]
fn a_change_that_throws_leaves_the_metadata_as_it_was() {
    let start =
        "m.setProperty(NS, 's', 'x'); m.appendArrayItem(NS, 'list', 0, 'x', XMPConst.PROP_IS_ARRAY); m.setStructField(NS, 'thing', NS, 'a', '1');";
    for (change, message) in [
        ("m.setStructField(NS, 's', NS, 'a', '1')", "Error: XMPMeta.setStructField: s/ex:a is not the field of a structure"),
        ("m.setProperty(NS, 'thing', 'x')", "Error: XMPMeta.setProperty: thing is not a simple property"),
        ("m.setStructField(NS, 'thing', NS, 'a', null, XMPConst.PROP_IS_STRUCT)", "Error: XMPMeta.setStructField: thing/ex:a is not a structure"),
        (
            "m.setStructField(NS, 'thing', NS, 'a', 'x', XMPConst.PROP_IS_STRUCT)",
            "RangeError: XMPMeta.setStructField: the value x is not available yet",
        ),
        ("m.setQualifier(NS, 'none', NS, 'q', 'w')", "Error: XMPMeta.setQualifier: none/?ex:q does not exist"),
        ("m.setQualifier(NS, 'thing/ex:none', NS, 'q', 'w')", "Error: XMPMeta.setQualifier: thing/ex:none/?ex:q does not exist"),
        ("m.setQualifier(NS, 'list[2]', NS, 'q', 'w')", "Error: XMPMeta.setQualifier: list[2]/?ex:q does not exist"),
        ("m.setStructField(NS, 'thing', XMPConst.NS_XML, 'a', 'x')", "Error: XMPMeta.setStructField: a is not a valid property name"),
        ("m.setProperty(NS, 'thing/a', 'x')", "Error: XMPMeta.setProperty: thing/a is not a valid property name"),
        ("m.setProperty(NS, 'list[0]', 'x')", "Error: XMPMeta.setProperty: list[0] is not a valid property name"),
        ("m.setProperty(NS, 'list[ex:k=\"b', 'x')", "Error: XMPMeta.setProperty: list[ex:k=\"b is not a valid property name"),
        ("m.setProperty(NS, 'list[?ex:q=\"none\"]', 'x')", "Error: XMPMeta.setProperty: list[?ex:q=\"none\"] does not exist"),
        ("m.setProperty(NS, 'new[?ex:q=\"none\"]', 'x')", "Error: XMPMeta.setProperty: new[?ex:q=\"none\"] does not exist"),
        ("m.setStructField(NS, 'list[?ex:q=\"none\"]', NS, 'a', '1')", "Error: XMPMeta.setStructField: list[?ex:q=\"none\"]/ex:a does not exist"),
        ("m.setQualifier(NS, 'list[?ex:q=\"none\"]', NS, 'r', '1')", "Error: XMPMeta.setQualifier: list[?ex:q=\"none\"]/?ex:r does not exist"),
        (
            "m.appendArrayItem(NS, 'list[?ex:q=\"none\"]', 0, 'y', XMPConst.PROP_IS_ARRAY)",
            "Error: XMPMeta.appendArrayItem: list[?ex:q=\"none\"] does not exist",
        ),
        ("m.appendArrayItem(NS, 'list[?ex:q=\"none\"]', 'y')", "Error: XMPMeta.appendArrayItem: list[?ex:q=\"none\"] is not an array"),
        ("m.insertArrayItem(NS, 'list[?ex:q=\"none\"]', 1, 'y')", "Error: XMPMeta.insertArrayItem: list[?ex:q=\"none\"] is not an array"),
        ("m.setArrayItem(NS, 'list[?ex:q=\"none\"]', 1, 'y')", "Error: XMPMeta.setArrayItem: list[?ex:q=\"none\"] is not an array"),
        ("m.deleteArrayItem(NS, 'list[?ex:q=\"none\"]', 1)", "RangeError: XMPMeta.deleteArrayItem: the array index 1 is out of range"),
        ("m.setProperty(NS, 's[?ex:q=\"w\"]', 'x')", "Error: XMPMeta.setProperty: s[?ex:q=\"w\"] is not an array"),
    ] {
        let got = text(&format!(
            "{start} var before = m.serialize(), thrown = 'no error'; try {{ {change}; }} catch (e) {{ thrown = e.name + ': ' + e.message; }}
             thrown + (m.serialize() === before ? '' : ' and changed')"
        ));
        assert_eq!(got, message, "{change}");
    }
}

#[test]
fn a_value_in_another_rdf_form_is_reached_whole() {
    let packet = "m = new XMPMeta(\"<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:ex='http://example.com/ns/'>\
        <ex:lit rdf:parseType='Literal'><ex:a>1</ex:a></ex:lit></rdf:Description></rdf:RDF>\");";
    assert_eq!(
        error(&format!("{packet} m.setProperty(NS, 'lit/ex:a', '2')")),
        "RangeError: XMPMeta.setProperty: the value lit/ex:a is not available yet"
    );
    holds(&format!("{packet} m.doesPropertyExist(NS, 'lit') && walk() === 'ex:lit'"));
}

/// A structure is nested as deep as a packet that is read may be, and no deeper.
#[test]
fn nesting_stops_at_the_depth_a_packet_may_have() {
    let nested = "var path = 'thing', message = '', made = 0;
        try {
            for (; made < 100; made++) { m.setProperty(NS, path + '/ex:n', null, XMPConst.PROP_IS_STRUCT); path += '/ex:n'; }
        } catch (e) { message = e.name + ': ' + e.message; }
        var again = new XMPMeta(m.serialize());
        [message, made > 50 && made < 64, again.doesPropertyExist(NS, path), again.doesPropertyExist(NS, path + '/ex:n')].join('|')";
    assert_eq!(text(nested), "RangeError: XMPMeta.setProperty: the XMP data is too large|true|true|false");
    assert_eq!(error("m.getProperty(NS, 'a' + new Array(66).join('/ex:n'))"), "RangeError: XMPMeta.getProperty: the XMP data is too large");
    holds("m.getProperty(NS, 'a' + new Array(65).join('/ex:n')) === undefined");
}

/// A value with more parts than a tree may hold is read whole, and its parts are refused.
#[test]
fn a_value_with_too_many_parts_is_refused() {
    let packet = "var items = new Array(66001).join(\"<rdf:li rdf:parseType='Resource'/>\");
        m = new XMPMeta(\"<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:ex='http://example.com/ns/'>\
        <ex:list><rdf:Bag>\" + items + \"</rdf:Bag></ex:list></rdf:Description></rdf:RDF>\");";
    assert_eq!(error(&format!("{packet} m.countArrayItems(NS, 'list')")), "RangeError: XMPMeta.countArrayItems: the XMP data is too large");
    // The options are those a short array of structures has.
    holds(&format!("{packet} m.getProperty(NS, 'list').options === 0x200 && m.iterator().next().options === 0x200"));
}

/// `m` with the unordered array `list` that holds `items`.
fn list_packet(items: &str) -> String {
    format!(
        "m = new XMPMeta(\"<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:ex='http://example.com/ns/'>\
         <ex:list><rdf:Bag>\" + {items} + \"</rdf:Bag></ex:list></rdf:Description></rdf:RDF>\");"
    )
}

/// 66,000 structures, more than a tree may hold.
const TOO_MANY: &str = "new Array(66001).join(\"<rdf:li rdf:parseType='Resource'/>\")";

/// An iterator reports a property with too many parts, throws only when it goes into it, and then
/// goes on with the next property.
#[test]
fn an_iterator_passes_a_value_with_too_many_parts() {
    let packet = format!("{} m.setProperty(DC, 'format', 'f');", list_packet(TOO_MANY));
    let walked = text(&format!(
        "{packet} var out = [walk(XMPConst.ITERATOR_JUST_CHILDREN)], it = m.iterator();
         out.push(it.next().path); try {{ it.next(); }} catch (e) {{ out.push(e.name + ': ' + e.message); }}
         out.push(it.next().path, it.next());
         it = m.iterator(); it.next(); it.skipSubtree(); out.push(it.next().path);
         out.join('|')"
    ));
    assert_eq!(walked, "ex:list dc:format|ex:list|RangeError: XMPIterator.next: the XMP data is too large|dc:format||dc:format");
    assert_eq!(
        error(&format!("{packet} m.iterator(XMPConst.ITERATOR_JUST_CHILDREN, NS, 'list').next()")),
        "RangeError: XMPIterator.next: the XMP data is too large"
    );
    // One item of an array of simple items is read without the others.
    let long = list_packet("new Array(70001).join('<rdf:li>v</rdf:li>')");
    holds(&format!("{long} var p = m.iterator(0, NS, 'list[2]').next(); p.path === 'ex:list[2]' && p.value === 'v'"));
}

/// A value with too many parts keeps its order, and the others are sorted.
#[test]
fn sorting_passes_a_value_with_too_many_parts() {
    let sorted = text(&format!(
        "{} m.setStructField(NS, 'thing', NS, 'b', '1'); m.setStructField(NS, 'thing', NS, 'a', '2'); m.setProperty(DC, 'format', 'f'); m.sort();
         var it = m.iterator(XMPConst.ITERATOR_JUST_CHILDREN, NS, 'thing');
         [walk(XMPConst.ITERATOR_JUST_CHILDREN), it.next().path, it.next().path].join('|')",
        list_packet(TOO_MANY)
    ));
    assert_eq!(sorted, "dc:format ex:list ex:thing|ex:thing/ex:a|ex:thing/ex:b");
}

/// The line breaks between the elements of a value do not count as its parts.
#[test]
fn an_indented_value_is_reached_by_part() {
    let item = "'<rdf:li>\\n<rdf:Description>\\n<ex:a>1</ex:a>\\n</rdf:Description>\\n</rdf:li>\\n'";
    let packet = list_packet(&format!("new Array(30001).join({item})"));
    let read = text(&format!("{packet} [m.countArrayItems(NS, 'list'), m.getProperty(NS, 'list[30000]/ex:a').value].join('|')"));
    assert_eq!(read, "30000|1");
}

/// A value read from too many elements is refused before it is read.
#[test]
fn a_value_with_too_many_elements_is_refused_unread() {
    let value = |count: usize| Value::Other {
        xml: format!("<p>{}</p>", vec!["<a b=\"&lt;>\">t</a>"; count].concat()),
        expanded_bytes: 0,
        options: 0,
        text: None,
        decls: 1,
    };
    assert_eq!(Tree::cost(&value(262_144)), Err(XmpError::TooLarge));
    let (small, large) = (Tree::cost(&value(10)).unwrap(), Tree::cost(&value(262_143)).unwrap());
    assert!(large.room > small.room && large.lookups > small.lookups, "{small:?} {large:?}");
}

/// A tree counts the room its lists and texts have besides what they hold.
#[test]
fn a_tree_counts_its_unused_room() {
    let array = |room: usize| {
        let mut items = Vec::with_capacity(room);
        items.push(Tree::leaf(String::new(), false));
        Tree::array(Form::Bag, items)
    };
    assert!(array(101).heap_bytes() >= array(1).heap_bytes() + 100 * std::mem::size_of::<Tree>());
    let mut text = String::with_capacity(1000);
    text.push('x');
    assert!(Tree::leaf(text, false).heap_bytes() >= Tree::leaf("x".to_string(), false).heap_bytes() + 999);
}

/// The room a value takes as parsed XML and as a tree is checked before it is read.
#[test]
fn reading_a_part_checks_the_heap_first() {
    let mut realm = realm();
    let packet = list_packet("new Array(30001).join(\"<rdf:li ex:q='w'>v</rdf:li>\")");
    realm.run(&format!("new ExternalObject('lib:AdobeXMPScript'); {SETUP} {packet} 0")).unwrap();
    let reads = || crate::xmp::tree::VALUE_READS.with(std::cell::Cell::get);
    for read in ["m.countArrayItems(NS, 'list')", "it.next()"] {
        realm.set_limits(Limits::default());
        realm.run("var it = m.iterator(); 0").unwrap();
        let before = reads();
        realm.run(read).unwrap();
        assert_eq!(reads() - before, 1, "{read}");
        realm.run("it = m.iterator(); 0").unwrap();
        realm.interp().collect_for_room();
        let baseline = realm.interp().settled_heap_bytes();
        // The value has less than 1 MiB of text, and its 60,000 parsed elements and texts take more
        // than 4 MiB.
        realm.set_limits(Limits { heap_bytes: baseline + (4 << 20), ..Limits::default() });
        let before = reads();
        let result = realm.run(read);
        assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{read}: {result:?}");
        assert_eq!(reads() - before, 0, "{read}: the value was read");
    }
}

/// An iterator that starts at one item of an array of simple items reserves no room for the others.
#[test]
fn an_iterator_at_one_item_counts_the_room_of_that_item() {
    let mut realm = realm();
    let packet = list_packet("new Array(30001).join(\"<rdf:li>v</rdf:li>\")");
    realm
        .run(&format!("new ExternalObject('lib:AdobeXMPScript'); {SETUP} {packet} var one = m.iterator(0, NS, 'list[2]'), all = m.iterator(); 0"))
        .unwrap();
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    // The copy of the property is counted as less than 3 MiB, and its 30,000 items as a tree take more
    // than 4 MiB besides.
    realm.set_limits(Limits { heap_bytes: baseline + (4 << 20), ..Limits::default() });
    let result = realm.run("all.next(); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{result:?}");
    realm.run("if (one.next().path !== 'ex:list[2]') throw new Error('another item'); 0").unwrap();
}

/// A text set in the `x-default` item is copied into each item that had its text. The copies take
/// fuel and room before they are made.
#[test]
fn a_text_copied_into_many_languages_takes_fuel_and_room_first() {
    let mut realm = realm();
    let src = format!(
        "new ExternalObject('lib:AdobeXMPScript'); {SETUP} var items = \"<rdf:li xml:lang='x-default'>a</rdf:li>\";
         for (var n = 0; n < 2000; n++) items += \"<rdf:li xml:lang='x-\" + n + \"'>a</rdf:li>\";
         m = new XMPMeta(\"<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:ex='http://example.com/ns/'>\
         <ex:thing rdf:parseType='Resource'><ex:t><rdf:Alt>\" + items + \"</rdf:Alt></ex:t></ex:thing></rdf:Description></rdf:RDF>\");
         var long = new Array(100001).join('x'); m.countArrayItems(NS, 'thing/ex:t')"
    );
    assert_eq!(realm.run(&src).unwrap(), JsValue::Number(2001.0));
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    let copies = || crate::xmp_classes::TEXT_COPIES.with(std::cell::Cell::get);
    // The copies of the long text take 200 MB.
    for (limits, kind) in [
        (Limits { fuel: 400_000, ..Limits::default() }, LimitKind::Fuel),
        (Limits { heap_bytes: baseline + (32 << 20), ..Limits::default() }, LimitKind::Heap),
    ] {
        realm.set_limits(limits);
        let before = copies();
        realm.run("m.setLocalizedText(NS, 'thing/ex:t', null, 'x-default', 'b'); 0").unwrap();
        assert_eq!(copies() - before, 2001, "{kind:?}");
        let before = copies();
        let result = realm.run("m.setLocalizedText(NS, 'thing/ex:t', null, 'x-default', long); 0");
        assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(kind)), "{kind:?}: {result:?}");
        assert_eq!(copies() - before, 0, "{kind:?}: the text was copied");
    }
}

/// The items a text is copied into are made beside the tree they come from, and both count before the
/// text is copied.
#[test]
fn a_text_copied_into_many_languages_counts_beside_its_tree() {
    let items: String = (0..2000).map(|n| format!("<rdf:li xml:lang='x-{n}'>a</rdf:li>")).collect();
    let packet = format!(
        "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:ex='http://example.com/ns/'>\
         <ex:thing rdf:parseType='Resource'><ex:t><rdf:Alt><rdf:li xml:lang='x-default'>a</rdf:li>{items}</rdf:Alt></ex:t></ex:thing>\
         </rdf:Description></rdf:RDF>"
    );
    let meta = xmp::parse(&packet, &mut Registry::default()).unwrap();
    let tree = Tree::from_value(&meta.props[0].value).unwrap().heap_bytes();
    let mut realm = realm();
    let src = format!("new ExternalObject('lib:AdobeXMPScript'); {SETUP} m = new XMPMeta({packet:?}); var long = new Array(4001).join('x'); 0");
    realm.run(&src).unwrap();
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    // The copies fit beside one of the two trees and not beside both.
    let copies = 2001 * (64 + 4000 + "x-default".len());
    realm.set_limits(Limits { heap_bytes: baseline + copies + tree + tree / 2, ..Limits::default() });
    let made = || crate::xmp_classes::TEXT_COPIES.with(std::cell::Cell::get);
    let before = made();
    let result = realm.run("m.setLocalizedText(NS, 'thing/ex:t', null, 'x-default', long); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{result:?}");
    assert_eq!(made() - before, 0, "the text was copied");
}

/// The strings a member has converted count toward the heap limit while the arguments after them run
/// script code.
#[test]
fn converted_arguments_count_while_later_ones_run() {
    let calls = [
        "XMPMeta.registerNamespace(long, again)",
        "XMPMeta.registerAlias(DC, long, again, 'x')",
        "m.getQualifier(DC, long, again, 'x')",
        "m.setStructField(DC, 'p', DC, long, again)",
        "m.setLocalizedText(DC, 'title', long, again, 'x')",
        "m.getLocalizedText(DC, 'title', long, again)",
    ];
    for call in calls {
        let mut realm = realm();
        let src = format!(
            "new ExternalObject('lib:AdobeXMPScript'); {SETUP} var long = new Array(1000001).join('n');
             var again = {{ toString: function () {{ call(); return 'p'; }} }}, call = function () {{ {call}; }}; long.length"
        );
        assert_eq!(realm.run(&src).unwrap(), JsValue::Number(1_000_000.0));
        realm.interp().collect_for_room();
        let baseline = realm.interp().settled_heap_bytes();
        realm.set_limits(Limits { heap_bytes: baseline + (12 << 20), ..Limits::default() });
        let result = realm.run("call(); 0");
        assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{call}: {result:?}");
    }
}

/// The sorted values count toward the heap limit while the ones after them are read.
#[test]
fn sorted_values_count_while_others_are_read() {
    let mut realm = realm();
    let src = format!(
        "new ExternalObject('lib:AdobeXMPScript'); {SETUP} var long = new Array((1 << 20) + 1).join('x');
         for (var n = 0; n < 5; n++) {{ m.setStructField(NS, 'p' + n, NS, 'b', long); m.setStructField(NS, 'p' + n, NS, 'a', ''); }}
         var one = new XMPMeta(); one.setStructField(NS, 'p', NS, 'b', long); one.setStructField(NS, 'p', NS, 'a', ''); 0"
    );
    realm.run(&src).unwrap();
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    // One value takes more than 13 MiB to read, sort and write, and each sorted one holds 1 MiB.
    realm.set_limits(Limits { heap_bytes: baseline + (16 << 20), ..Limits::default() });
    realm.run("one.sort(); 0").unwrap();
    let result = realm.run("m.sort(); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{result:?}");
}

/// Writing a changed value takes fuel and room for its escaped text before the text is written, also
/// when the value is then refused.
#[test]
fn escaping_a_changed_value_takes_fuel_and_room_first() {
    let mut realm = realm();
    let src = format!(
        "new ExternalObject('lib:AdobeXMPScript'); {SETUP} var small = new Array(1500001).join('&'), large = new Array(2000001).join('&');
         var refused = 0, set = function () {{ try {{ m.setStructField(NS, 'thing', NS, 'a', large); }} catch (e) {{ refused++; }} }}; set(); refused"
    );
    assert_eq!(realm.run(&src).unwrap(), JsValue::Number(1.0));
    realm.set_limits(Limits { fuel: 2_000_000, ..Limits::default() });
    let result = realm.run("for (var n = 0; n < 20; n++) set(); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Fuel)), "{result:?}");
    realm.set_limits(Limits::default());
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    realm.set_limits(Limits { heap_bytes: baseline + (10 << 20), ..Limits::default() });
    let result = realm.run("m.setStructField(NS, 'thing', NS, 'a', small); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{result:?}");
}

/// The room of a packet with escaped text is checked before the packet is written.
#[test]
fn serializing_checks_the_heap_first() {
    let mut realm = realm();
    let src = format!("new ExternalObject('lib:AdobeXMPScript'); {SETUP} m.setProperty(NS, 'p', new Array(3000001).join('&')); 0");
    realm.run(&src).unwrap();
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    realm.set_limits(Limits { heap_bytes: baseline + (10 << 20), ..Limits::default() });
    let result = realm.run("m.serialize(); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{result:?}");
}

/// A text made for a call counts beside the string or the array made from it.
#[test]
fn a_text_counts_beside_what_is_made_from_it() {
    let long = "new Array(7 * 1024 + 1).join(new Array(1025).join('x'))";
    let whole = format!("m.setProperty(NS, 'p', {long})");
    let calls = [
        ("for (var n = 0; n < 300; n++) XMPMeta.registerNamespace('urn:' + n + new Array(901).join('u'), 'p' + n)", "XMPMeta.dumpNamespaces()", ""),
        ("for (var n = 0; n < 300; n++) XMPMeta.registerAlias(NS, 'n' + n + new Array(901).join('n'), DC, 'x' + n)", "XMPMeta.dumpAliases()", ""),
        (whole.as_str(), "m.serialize()", ""),
        (whole.as_str(), "m.dumpObject()", ""),
        (whole.as_str(), "m.getProperty(NS, 'p')", ".value"),
        ("m.setProperty(NS, 'p', new Array(100001).join('x'))", "m.serializeToArray()", ""),
    ];
    for (setup, call, text) in calls {
        let mut realm = realm();
        realm.run(&format!("new ExternalObject('lib:AdobeXMPScript'); {SETUP} {setup}; var kept; 0")).unwrap();
        realm.interp().collect_for_room();
        let baseline = realm.interp().settled_heap_bytes();
        let Ok(JsValue::Number(length)) = realm.run(&format!("kept = {call}; kept{text}.length")) else { panic!("{call}") };
        let length = length as usize;
        realm.interp().collect_for_room();
        let made = realm.interp().settled_heap_bytes() - baseline;
        let mut limited = |room: usize| {
            realm.set_limits(Limits::default());
            realm.run("kept = undefined; 0").unwrap();
            realm.interp().collect_for_room();
            let baseline = realm.interp().settled_heap_bytes();
            realm.set_limits(Limits { heap_bytes: baseline + room, ..Limits::default() });
            realm.run(&format!("kept = {call}; 0"))
        };
        // Room for what is made and half of the text.
        let result = limited(made + length / 2);
        assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{call}: {result:?}");
        let result = limited(2 * made + 2 * length);
        assert!(result.is_ok(), "{call}: {result:?}");
    }
}

/// A long name or namespace takes fuel for its bytes, also when nothing has it.
#[test]
fn long_names_take_fuel() {
    let mut realm = realm();
    let src = format!(
        "new ExternalObject('lib:AdobeXMPScript'); {SETUP} var long = new Array(1000001).join('n'), brief = 'n', name;
         XMPMeta.getNamespacePrefix(long); 0"
    );
    realm.run(&src).unwrap();
    for call in [
        "XMPMeta.resolveAlias(NS, name)",
        "XMPMeta.deleteAlias(NS, name)",
        "XMPMeta.registerAlias(NS, name, DC, 'x')",
        "XMPMeta.deleteNamespace(name)",
        "XMPMeta.getNamespacePrefix(name)",
        "XMPMeta.getNamespaceURI(name)",
        "XMPMeta.registerNamespace(name, 'x')",
        "m.getStructField(NS, 'thing', NS, name)",
        "m.doesStructFieldExist(NS, 'thing', name, 'a')",
        "m.getQualifier(NS, 'thing', NS, name)",
    ] {
        let ten = |name: &str| format!("name = {name}; for (var n = 0; n < 10; n++) {{ try {{ {call}; }} catch (e) {{}} }} 0");
        realm.set_limits(Limits { fuel: 10_000, ..Limits::default() });
        let result = realm.run(&ten("brief"));
        assert!(result.is_ok(), "{call}: {result:?}");
        let result = realm.run(&ten("long"));
        assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Fuel)), "{call}: {result:?}");
    }
}

/// Looking for a language takes fuel for the languages it is compared with, and the copies of an item's
/// text count before they are made.
#[test]
fn an_item_found_by_its_language_takes_fuel_and_room_first() {
    let mut realm = realm();
    let packet = list_packet(
        "(function () { var tag = new Array(8001).join('t'), all = []; for (var n = 0; n < 500; n++) all.push(\"<rdf:li xml:lang='\" + tag + n + \"'>v</rdf:li>\");
           all.push(\"<rdf:li xml:lang='fr'>\" + new Array(2 * 1024 + 1).join(new Array(1025).join('x')) + '</rdf:li>'); return all.join(''); })()",
    );
    realm.run(&format!("new ExternalObject('lib:AdobeXMPScript'); {SETUP} {packet} var found; 0")).unwrap();
    let exists = |times: usize| format!("for (var n = 0; n < {times}; n++) found = m.doesPropertyExist(NS, \"list[?xml:lang='de']\"); found");
    // The 500 languages have 4 MB, which is more than 15,000 units of fuel.
    realm.set_limits(Limits { fuel: 20_000, ..Limits::default() });
    assert_eq!(realm.run(&exists(1)).unwrap(), JsValue::Bool(false));
    let result = realm.run(&exists(10));
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Fuel)), "{result:?}");
    realm.set_limits(Limits::default());
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    // Room for one copy of the 2 MiB text and not for two.
    realm.set_limits(Limits { heap_bytes: baseline + (3 << 20), ..Limits::default() });
    let copies = || xmp::ITEM_COPIES.with(std::cell::Cell::get);
    let before = copies();
    let result = realm.run("m.doesPropertyExist(NS, \"list[?xml:lang='fr']\"); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{result:?}");
    assert_eq!(copies() - before, 0, "the item was copied");
}

/// An item given by its position takes no fuel for the other items of its array.
#[test]
fn an_item_found_by_its_position_takes_fuel_for_itself() {
    let mut realm = realm();
    let packet = list_packet("new Array(70001).join('<rdf:li>v</rdf:li>') + \"<rdf:li xml:lang='fr'>w</rdf:li>\"");
    realm.run(&format!("new ExternalObject('lib:AdobeXMPScript'); {SETUP} {packet} 0")).unwrap();
    // Looking at each of the 70,001 items takes more than 6,000 units of fuel.
    realm.set_limits(Limits { fuel: 20_000, ..Limits::default() });
    let read =
        "var n, found = 0; for (n = 0; n < 10; n++) if (m.getQualifier(NS, 'list[70001]', XMPConst.NS_XML, 'lang').value === 'fr') found++; found";
    assert_eq!(realm.run(read).unwrap(), JsValue::Number(10.0));
    let search = "for (n = 0; n < 10; n++) m.doesPropertyExist(NS, \"list[?xml:lang='fr']\"); 0";
    let result = realm.run(search);
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Fuel)), "{result:?}");
}

/// The room the elements of a packet take is checked before the packet is read.
#[test]
fn reading_a_packet_checks_the_heap_first() {
    let mut realm = realm();
    realm.run("new ExternalObject('lib:AdobeXMPScript'); var packet = '<r>' + new Array(100001).join('<a/>') + '</r>'; packet.length").unwrap();
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    realm.set_limits(Limits { heap_bytes: baseline + (8 << 20), ..Limits::default() });
    let result = realm.run("new XMPMeta(packet); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{result:?}");
}

/// The copies of a packet's text count toward the heap limit before the packet is read, also when it
/// has few elements.
#[test]
fn the_text_of_a_packet_counts_before_it_is_read() {
    let mut realm = realm();
    let src = format!(
        "new ExternalObject('lib:AdobeXMPScript'); {SETUP} var packet = \"<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
         <rdf:Description xmlns:ex='http://example.com/ns/'><ex:p>\" + new Array((2 << 20) + 1).join('x') + \"</ex:p></rdf:Description></rdf:RDF>\";
         packet.length > 0 && new XMPMeta(packet).getProperty(NS, 'p').value.length"
    );
    assert_eq!(realm.run(&src).unwrap(), JsValue::Number(f64::from(2 << 20)));
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    // The metadata takes 2 MiB, and the copies made to read it 8 MiB.
    realm.set_limits(Limits { heap_bytes: baseline + (7 << 20), ..Limits::default() });
    let result = realm.run("new XMPMeta(packet); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{result:?}");
}

/// A long text is escaped in pieces, which do not split a character.
#[test]
fn a_long_text_is_escaped_whole() {
    let read = read_twice(
        "var long = 'a' + new Array(50001).join('\\u00E9&<'); m.setStructField(NS, 'thing', NS, 'a', long); m.setQualifier(NS, 'thing/ex:a', XMPConst.NS_XML, 'lang', 'en')",
        "m.getStructField(NS, 'thing', NS, 'a').value === long",
    );
    assert_eq!(read, ["true"; 2]);
}

/// The bytes of a packet read from an array count toward the heap limit while its getters run.
#[test]
fn packet_bytes_count_while_getters_run() {
    let mut realm = realm();
    let src = format!(
        "new ExternalObject('lib:AdobeXMPScript'); {SETUP} var bytes = []; for (var n = 0; n < 100000; n++) bytes.push(60);
         Object.defineProperty(bytes, '100000', {{ get: function () {{ new XMPMeta(bytes); return 60; }} }}); bytes.length"
    );
    assert_eq!(realm.run(&src).unwrap(), JsValue::Number(100_001.0));
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    realm.set_limits(Limits { heap_bytes: baseline + (1 << 20), ..Limits::default() });
    let result = realm.run("new XMPMeta(bytes); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{result:?}");
}

/// A structure, an array with languages, a value with a qualifier and a simple value.
const TREE: &str = "m.setProperty(DC, 'format', 'f'); m.setLocalizedText(DC, 'title', null, 'en', 'Hi'); m.setStructField(NS, 'thing', NS, 'a', '1');
    m.setProperty(DC, 'source', 's'); m.setQualifier(DC, 'source', NS, 'q', 'w');";

#[test]
fn an_iterator_walks_each_property_and_its_parts() {
    let all = text(&format!("{TREE} walk()"));
    assert_eq!(
        all,
        "dc:format dc:title dc:title[1] dc:title[1]/?xml:lang dc:title[2] dc:title[2]/?xml:lang dc:source dc:source/?ex:q ex:thing ex:thing/ex:a"
    );
    for (arguments, paths) in [
        ("XMPConst.ITERATOR_JUST_CHILDREN", "dc:format dc:title dc:source ex:thing"),
        ("XMPConst.ITERATOR_JUST_CHILDREN, DC, 'title'", "dc:title[1] dc:title[2]"),
        ("0, DC, 'title[2]'", "dc:title[2] dc:title[2]/?xml:lang"),
        ("XMPConst.ITERATOR_JUST_LEAFNODES | XMPConst.ITERATOR_OMIT_QUALIFIERS", "dc:format dc:title[1] dc:title[2] dc:source ex:thing/ex:a"),
        ("XMPConst.ITERATOR_JUST_LEAFNAMES, NS", "ex:thing ex:a"),
        ("XMPConst.ITERATOR_JUST_LEAFNAMES, DC, 'title[1]'", "[1] ?xml:lang"),
        ("0, DC, 'none'", ""),
        ("0, DC, 'title[9]'", ""),
    ] {
        assert_eq!(text(&format!("{TREE} walk({arguments})")), paths, "{arguments}");
    }
}

/// Each `XMPProperty` names its own node, which `getProperty` gives with the same value.
#[test]
fn iterated_properties_read_back_by_their_paths() {
    let count = run(&format!(
        "{SETUP}{TREE} m.setProperty(NS, 'word', 'w'); m.setQualifier(NS, 'word', XMPConst.NS_XML, 'lang', 'en'); var it = m.iterator(), n = 0, p;
         while ((p = it.next()) !== null) {{
             var q = m.getProperty(p.namespace, p.path);
             if (q.value !== p.value || q.options !== p.options || q.path !== p.path || q.locale !== p.locale) throw new Error(p.path);
             n++;
         }}
         it.next() === null && m.getProperty(NS, 'word').locale === 'en' && n"
    ));
    assert_eq!(count, JsValue::Number(12.0));
}

#[test]
fn an_iterator_skips_and_keeps_its_own_copy() {
    let skipped = text(&format!(
        "{TREE} var out = [], it = m.iterator(); it.next(); it.next(); it.next(); it.skipSiblings(); out.push(it.next().path);
         it = m.iterator(); it.next(); it.next(); it.skipSubtree(); out.push(it.next().path);
         it = m.iterator(); it.next(); it.skipSiblings(); out.push(it.next().path);
         it = m.iterator(); m.deleteProperty(DC, 'format'); out.push(it.next().path); out.join(' ')"
    ));
    assert_eq!(skipped, "dc:source dc:source ex:thing dc:format");
    assert_eq!(error("m.iterator(1)"), "RangeError: XMPMeta.iterator: the value 0x1 is not available yet");
    assert_eq!(error("m.iterator(0, null, 'title')"), "Error: XMPMeta.iterator: a property name needs a namespace");
    assert_eq!(error("m.iterator().next.call(m)"), "TypeError: XMPIterator.next: the object is not an XMPIterator object");
}

/// Steps through an iterator, renames the namespace `NS` where asked and lists each path, marked with
/// `!` when `getProperty` does not give the same value for it.
const RENAMED: &str = "function rename(prefix) { XMPMeta.deleteNamespace(NS); XMPMeta.registerNamespace(NS, prefix); }
    function step(it) {
        var p = it.next();
        if (p === null) return 'end';
        var q = m.getProperty(p.namespace, p.path);
        return p.path + (q !== undefined && q.value === p.value && q.options === p.options ? '' : '!');
    }";

/// A namespace that gets another prefix between two steps has it in every part of the paths after it:
/// the property, the values around the one given, and the properties still to come.
#[test]
fn an_iterator_gives_the_current_prefixes() {
    let walked = text(&format!(
        "{RENAMED} m.setStructField(NS, 'thing', NS, 'a', '1'); m.setStructField(NS, 'thing/ex:b', NS, 'c', '2'); m.setStructField(NS, 'thing/ex:b', NS, 'd', '3');
         m.setProperty(NS, 'last', 'v'); var it = m.iterator(), out = [step(it)];
         rename('one'); out.push(step(it), step(it)); rename('two'); out.push(step(it)); rename('three'); out.push(step(it));
         rename('four'); out.push(step(it), step(it)); out.join(' ')"
    ));
    assert_eq!(walked, "ex:thing one:thing/one:a one:thing/one:b two:thing/two:b/two:c three:thing/three:b/three:d four:last end");
}

/// The path a script gave keeps its spelling until a namespace has another prefix.
#[test]
fn an_iterator_over_a_named_property_gives_the_current_prefixes() {
    let start = format!(
        "{RENAMED} m.setStructField(NS, 'thing', NS, 'a', '1'); m.setLocalizedText(NS, 'title', null, 'en', 'Hi');
         m.appendArrayItem(NS, 'list', XMPConst.PROP_IS_STRUCT, null, XMPConst.PROP_IS_ARRAY); m.setStructField(NS, 'list[1]', NS, 'k', 'b\"c');
         m.setQualifier(NS, 'list[1]', NS, 'q', 'w]/[');"
    );
    for (path, before, after) in [
        ("thing/ex:a", "ex:thing/ex:a", "now:thing/now:a"),
        ("ex:thing/ex:a", "ex:thing/ex:a", "now:thing/now:a"),
        ("list[ex:k='b\"c']/ex:k", "ex:list[ex:k='b\"c']/ex:k", "now:list[now:k=\"b\"\"c\"]/now:k"),
        ("list[@ex:q='w]/[']/ex:k", "ex:list[@ex:q='w]/[']/ex:k", "now:list[?now:q=\"w]/[\"]/now:k"),
        ("title[@xml:lang='en']", "ex:title[@xml:lang='en']", "now:title[?xml:lang=\"en\"]"),
        ("title[1]", "ex:title[1]", "now:title[1]"),
        ("title[last()]/?xml:lang", "ex:title[last()]/?xml:lang", "now:title[last()]/?xml:lang"),
    ] {
        let given = text(&format!("{start} step(m.iterator(0, NS, {path:?}))"));
        assert_eq!(given, before, "{path}");
        let renamed = text(&format!("{start} var it = m.iterator(0, NS, {path:?}); rename('now'); step(it)"));
        assert_eq!(renamed, after, "{path}");
    }
    // An alias stands for the first item, which its path does not name.
    let alias = text(
        "XMPMeta.registerAlias(NS, 'author', DC, 'creator', XMPConst.ALIAS_TO_ORDERED_ARRAY); m.setProperty(NS, 'author', 'Ann');
         var named = m.iterator(0, NS, 'author'), all = m.iterator(XMPConst.ITERATOR_INCLUDE_ALIASES, NS);
         XMPMeta.deleteNamespace(NS); XMPMeta.registerNamespace(NS, 'now'); [named.next().path, all.next().path].join(' ')",
    );
    assert_eq!(alias, "now:author now:author");
}

/// A step to a value whose path has a deleted namespace throws, and the values with other
/// namespaces are still given.
#[test]
fn an_iterator_passes_a_deleted_namespace() {
    let message = "XMPIterator.next: the metadata uses a namespace that is not registered";
    let next = "function next(it) { try { return it.next().path; } catch (e) { return e.message; } }";
    let roots = text(&format!(
        "{next} m.setStructField(NS, 'thing', NS, 'a', '1'); m.setProperty(NS, 'p', 'v'); m.setProperty(DC, 'format', 'f');
         var it = m.iterator(), out = [next(it)]; XMPMeta.deleteNamespace(NS); out.push(next(it), next(it), next(it), it.next()); out.join('|')"
    ));
    assert_eq!(roots, format!("ex:thing|{message}|{message}|dc:format|"));
    // The field given before the deletion does not keep the one after it from being given.
    let fields = text(&format!(
        "{next} m.setStructField(DC, 'source', NS, 'a', '1'); m.setStructField(DC, 'source', DC, 'b', '2');
         var it = m.iterator(), out = [next(it), next(it)]; XMPMeta.deleteNamespace(NS); out.push(next(it), it.next()); out.join('|')"
    ));
    assert_eq!(fields, "dc:source|dc:source/ex:a|dc:source/dc:b|");
}

/// The properties an iterator keeps count toward the heap limit.
#[test]
fn iterators_charge_the_heap_for_their_copies() {
    let mut realm = realm();
    let src = format!("new ExternalObject('lib:AdobeXMPScript'); {SETUP} m.setProperty(NS, 'p', new Array(100001).join('x')); var kept = []; 0");
    realm.run(&src).unwrap();
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    realm.set_limits(Limits { heap_bytes: baseline + (8 << 20), ..Limits::default() });
    let result = realm.run("for (var n = 0; n < 1000; n++) kept.push(m.iterator()); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{result:?}");
}

/// An iterator over one namespace takes no room or fuel for the values in the others.
#[test]
fn an_iterator_is_charged_for_the_properties_it_visits() {
    let mut realm = realm();
    let src = format!(
        "new ExternalObject('lib:AdobeXMPScript'); {SETUP} m.setProperty(DC, 'source', new Array(1000001).join('x')); m.setProperty(NS, 'p', 'v'); 0"
    );
    realm.run(&src).unwrap();
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    realm.set_limits(Limits { heap_bytes: baseline + (256 << 10), ..Limits::default() });
    assert_eq!(realm.run("m.iterator(0, NS).next().path").ok(), Some(JsValue::String("ex:p".into())));
    let all = realm.run("m.iterator(); 0");
    assert!(matches!(all, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{all:?}");
}

/// Each step of an iterator's path has a copy of its namespace, which counts toward the heap limit.
#[test]
fn iterators_charge_the_heap_for_the_steps_of_their_paths() {
    let mut realm = realm();
    let src = format!(
        "new ExternalObject('lib:AdobeXMPScript'); {SETUP} XMPMeta.registerNamespace('http://long/' + new Array(1001).join('u') + '/', 'w');
         m.setProperty(NS, 'p', 'v'); var path = 'p' + new Array(65).join('/w:n'), kept = []; m.iterator(0, NS, 'p').next().path"
    );
    assert_eq!(realm.run(&src).unwrap(), JsValue::String("ex:p".into()));
    realm.interp().collect_for_room();
    let baseline = realm.interp().settled_heap_bytes();
    realm.set_limits(Limits { heap_bytes: baseline + (8 << 20), ..Limits::default() });
    // The 500 iterators would hold more than 30 MB, nearly all of it in their steps.
    let result = realm.run("for (var n = 0; n < 500; n++) kept.push(m.iterator(0, NS, path)); 0");
    assert!(matches!(result, Err(ref error) if error.kind == RunErrorKind::Limit(LimitKind::Heap)), "{result:?}");
}

#[test]
fn an_alias_leads_to_a_property_or_an_item() {
    let ordered = "XMPMeta.registerAlias(NS, 'author', DC, 'creator', XMPConst.ALIAS_TO_ORDERED_ARRAY);
        XMPMeta.registerAlias(NS, 'author', DC, 'creator', XMPConst.ALIAS_TO_ORDERED_ARRAY);
        m.setProperty(NS, 'author', 'Ann'); m.setProperty(NS, 'author', 'Bea'); m.appendArrayItem(DC, 'creator', 'Cy');
        var p = m.getProperty(NS, 'author'), a = XMPMeta.resolveAlias(NS, 'author');
        var out = [p.value, p.path, p.namespace === NS, m.getProperty(DC, 'creator').options, m.countArrayItems(DC, 'creator'),
            a.namespace === DC, a.name, a.arrayForm === XMPConst.ALIAS_TO_ORDERED_ARRAY];
        m.deleteProperty(NS, 'author'); out.push(m.getProperty(NS, 'author').value);
        XMPMeta.deleteAlias(NS, 'author'); XMPMeta.deleteAlias(NS, 'author');
        out.push(XMPMeta.resolveAlias(NS, 'author'), m.getProperty(NS, 'author')); out.join('|')";
    assert_eq!(text(ordered), "Bea|author|true|1536|2|true|creator|true|Cy||");
    let localized = "XMPMeta.registerAlias(NS, 'heading', DC, 'title', XMPConst.ALIAS_TO_ALT_TEXT); m.setProperty(NS, 'heading', 'Hi');
        m.setLocalizedText(NS, 'heading', null, 'fr', 'Salut');
        [m.getLocalizedText(DC, 'title', null, 'x-default').value, m.getLocalizedText(NS, 'heading', null, 'fr').value, m.countArrayItems(DC, 'title')].join('|')";
    assert_eq!(text(localized), "Hi|Salut|2");
    // The item an alias makes is a structure when a field of it is set.
    let field = "XMPMeta.registerAlias(NS, 'author', DC, 'creator', XMPConst.ALIAS_TO_ORDERED_ARRAY); m.setStructField(NS, 'author', NS, 'first', 'Ann');
        [m.getStructField(NS, 'author', NS, 'first').path, m.getProperty(DC, 'creator[1]/ex:first').value, m.countArrayItems(DC, 'creator')].join('|')";
    assert_eq!(text(field), "author/ex:first|Ann|1");
}

/// Metadata that holds a property with the name of an alias keeps it within reach.
#[test]
fn a_property_comes_before_an_alias_of_its_name() {
    let own = text(
        "m.setProperty(NS, 'kind', 'own'); m.setProperty(DC, 'format', 'f'); XMPMeta.registerAlias(NS, 'kind', DC, 'format', 0);
         var out = [m.getProperty(NS, 'kind').value, walk(XMPConst.ITERATOR_INCLUDE_ALIASES)];
         m.deleteProperty(NS, 'kind'); out.push(m.getProperty(NS, 'kind').value, walk(XMPConst.ITERATOR_INCLUDE_ALIASES)); out.join('|')",
    );
    assert_eq!(own, "own|ex:kind dc:format|f|dc:format ex:kind");
}

/// A value that was changed by part can be read by part, also when most of its items have a qualifier.
#[test]
fn a_changed_value_stays_within_reach() {
    let packet = "var items = new Array(30001).join(\"<rdf:li ex:q='w'>v</rdf:li>\");
        m = new XMPMeta(\"<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:ex='http://example.com/ns/'>\
        <ex:list><rdf:Bag>\" + items + \"</rdf:Bag></ex:list></rdf:Description></rdf:RDF>\");";
    let changed = text(&format!(
        "{packet} m.setProperty(NS, 'list[1]', 'x'); [m.getProperty(NS, 'list[1]').value, m.countArrayItems(NS, 'list'), m.doesQualifierExist(NS, 'list[30000]', NS, 'q')].join('|')"
    ));
    assert_eq!(changed, "x|30000|true");
    // An array longer than a tree can be stays as it is when its form is set again.
    let long = "var items = new Array(70001).join('<rdf:li>v</rdf:li>');
        m = new XMPMeta(\"<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:ex='http://example.com/ns/'>\
        <ex:list><rdf:Bag>\" + items + \"</rdf:Bag></ex:list></rdf:Description></rdf:RDF>\");";
    assert_eq!(
        run(&format!("{SETUP}{long} m.setProperty(NS, 'list', null, XMPConst.PROP_IS_ARRAY); m.countArrayItems(NS, 'list')")),
        JsValue::Number(70000.0)
    );
    // Its items are still read one at a time.
    let items = "[m.getArrayItem(NS, 'list', 70000).value, m.getProperty(NS, 'list[70000]').value, m.getArrayItem(NS, 'list', 70001)].join('|')";
    assert_eq!(text(&format!("{long} {items}")), "v|v|");
    let packet = list_packet("new Array(70001).join('<rdf:li>v</rdf:li>') + \"<rdf:li xml:lang='fr'>w</rdf:li>\"");
    let language = r#"var path = "list[?xml:lang='fr']", none = "list[?xml:lang='de']";
        [m.getProperty(NS, path).value, m.getProperty(NS, path).locale, m.doesPropertyExist(NS, path), m.getProperty(NS, none), m.doesPropertyExist(NS, none),
         m.getQualifier(NS, 'list[70001]', XMPConst.NS_XML, 'lang').value, m.doesQualifierExist(NS, 'list[1]', XMPConst.NS_XML, 'lang')].join('|')"#;
    assert_eq!(text(&format!("{packet} {language}")), "w|fr|true||false|fr|false");
}

/// Each step of a walk costs the same, however many nodes the property has.
#[test]
fn a_long_array_is_walked_step_by_step() {
    let long = "var items = new Array(60001).join('<rdf:li>v</rdf:li>');
        m = new XMPMeta(\"<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:ex='http://example.com/ns/'>\
        <ex:list><rdf:Bag>\" + items + \"</rdf:Bag></ex:list></rdf:Description></rdf:RDF>\");";
    let walked = run(&format!("{SETUP}{long} var it = m.iterator(), n = 0; while (it.next() !== null) n++; n"));
    assert_eq!(walked, JsValue::Number(60001.0));
}

#[test]
fn aliases_are_listed_iterated_and_checked() {
    let two =
        "XMPMeta.registerAlias(NS, 'author', DC, 'creator', XMPConst.ALIAS_TO_ORDERED_ARRAY); XMPMeta.registerAlias(NS, 'kind', DC, 'format', 0);
        m.setProperty(NS, 'author', 'Ann'); m.setProperty(NS, 'kind', 'f');";
    assert_eq!(
        text(&format!("{two} XMPMeta.dumpAliases()")),
        "ex:author => dc:creator (first item of an ordered array)\nex:kind => dc:format (property)\n"
    );
    assert_eq!(
        text(&format!("{two} [walk(0, NS), walk(XMPConst.ITERATOR_INCLUDE_ALIASES, NS), walk()].join('|')")),
        "|ex:author ex:kind|dc:creator dc:creator[1] dc:format"
    );
    for (args, name) in [
        // Another form, another property, an alias of an alias, and an alias for a property that has one.
        ("NS, 'author', DC, 'creator', XMPConst.ALIAS_TO_SIMPLE_PROP", "author"),
        ("NS, 'author', DC, 'title', XMPConst.ALIAS_TO_ORDERED_ARRAY", "author"),
        ("NS, 'writer', DC, 'creator', XMPConst.ALIAS_TO_ARRAY", "writer"),
        ("NS, 'second', NS, 'author', 0", "second"),
        ("DC, 'creator', NS, 'other', 0", "creator"),
        ("NS, 'self', NS, 'self', 0", "self"),
    ] {
        assert_eq!(
            error(&format!("{two} XMPMeta.registerAlias({args})")),
            format!("Error: XMPMeta.registerAlias: the alias {name} conflicts with an alias registered before"),
            "{args}"
        );
    }
    assert_eq!(error("XMPMeta.registerAlias(NS, 'a', DC, 'b', 0x100)"), "RangeError: XMPMeta.registerAlias: the value 0x100 is not available yet");
    assert_eq!(error("XMPMeta.registerAlias(NS, 'a[1]', DC, 'b', 0)"), "Error: XMPMeta.registerAlias: a[1] is not a valid property name");
}

#[test]
fn aliases_stop_at_their_limit_and_give_back_their_bytes() {
    let mut aliases = Aliases::default();
    let alias = |n: usize| Alias { ns: "b".into(), name: format!("p{n}"), form: AliasForm::Simple };
    for n in 0..4096 {
        let growth = aliases.growth("a", &format!("n{n}"), &alias(n)).unwrap();
        assert!(growth > 0, "alias {n}");
        aliases.add("a".into(), format!("n{n}"), alias(n), growth);
    }
    assert_eq!(aliases.growth("a", "one-more", &alias(4096)), Err(Refused::TooMany));
    assert_eq!(aliases.growth("a", "n7", &alias(7)), Ok(0));
    let held = aliases.bytes();
    assert_eq!(aliases.remove(|_, _, _| true), held);
    assert_eq!((aliases.bytes(), aliases.iter().count()), (0, 0));
}

#[test]
fn sorting_orders_properties_fields_and_items() {
    let sorted = text(
        "m.setStructField(NS, 'z', NS, 'b', '1'); m.setStructField(NS, 'z', NS, 'a', '2'); m.setProperty(NS, 'c', '3'); m.setProperty(DC, 'x', '4');
         m.setLocalizedText(DC, 't', null, 'fr', 'F'); m.setLocalizedText(DC, 't', null, 'de', 'D');
         m.appendArrayItem(DC, 'subject', 0, 'two', XMPConst.PROP_IS_ARRAY); m.appendArrayItem(DC, 'subject', 'one');
         m.appendArrayItem(DC, 'steps', 0, 'two', XMPConst.PROP_IS_ARRAY | XMPConst.ARRAY_IS_ORDERED); m.appendArrayItem(DC, 'steps', 'one');
         m.sort();
         [walk(XMPConst.ITERATOR_JUST_LEAFNODES | XMPConst.ITERATOR_OMIT_QUALIFIERS), m.getProperty(DC, 'subject[1]').value, m.getProperty(DC, 'steps[1]').value,
          m.getProperty(DC, 't[1]').locale, m.getProperty(DC, 't[2]').locale].join('|')",
    );
    assert_eq!(
        sorted,
        "dc:steps[1] dc:steps[2] dc:subject[1] dc:subject[2] dc:t[1] dc:t[2] dc:t[3] dc:x ex:c ex:z/ex:a ex:z/ex:b|one|two|x-default|de"
    );
}

/// The values inside a qualifier are sorted, and the qualifiers of a value keep their order.
#[test]
fn sorting_goes_into_qualifiers() {
    let sorted = text(
        "m.setProperty(DC, 'source', 's'); m.setQualifier(DC, 'source', NS, 'z', 'w');
         m.setStructField(DC, 'source/?ex:q', NS, 'b', '1'); m.setStructField(DC, 'source/?ex:q', NS, 'a', '2');
         var before = walk(0, DC, 'source'); m.sort(); before + '|' + walk(0, DC, 'source')",
    );
    let (z, q) = ("dc:source dc:source/?ex:z", "dc:source/?ex:q");
    assert_eq!(sorted, format!("{z} {q} {q}/ex:b {q}/ex:a|{z} {q} {q}/ex:a {q}/ex:b"));
}

#[test]
fn a_deleted_namespace_takes_its_aliases_with_it() {
    let deleted = "XMPMeta.registerAlias(NS, 'kind', DC, 'format', 0); m.setProperty(NS, 'p', 'v');
        var out = [XMPMeta.dumpNamespaces().indexOf('ex: => http://example.com/ns/\\n') >= 0];
        XMPMeta.deleteNamespace(NS); XMPMeta.deleteNamespace(NS);
        out.push(XMPMeta.getNamespaceURI('ex'), XMPMeta.dumpNamespaces().indexOf('ex:') < 0, XMPMeta.dumpAliases() === '');
        try { m.serialize(); } catch (e) { out.push(e.message); }
        XMPMeta.registerNamespace(NS, 'again'); out.push(m.serialize().indexOf('<again:p>v</again:p>') > 0); out.join('|')";
    assert_eq!(text(deleted), "true||true|true|XMPMeta.serialize: the metadata uses a namespace that is not registered|true");
    // A structure in the namespace is kept as it was stored, and its property is refused as well.
    let kept = "m.setStructField(NS, 'thing', DC, 'a', '1'); XMPMeta.deleteNamespace(NS); var out = [];
        ['serialize', 'dumpObject', 'serializeToArray'].forEach(function (name) { try { m[name](); out.push(name); } catch (e) { out.push(e.message); } });
        XMPMeta.registerNamespace(NS, 'again'); out.push(new XMPMeta(m.serialize()).getProperty(NS, 'thing/dc:a').value); out.join('|')";
    let refused =
        ["serialize", "dumpObject", "serializeToArray"].map(|name| format!("XMPMeta.{name}: the metadata uses a namespace that is not registered"));
    assert_eq!(text(kept), format!("{}|1", refused.join("|")));
    // An argument that deletes the namespace of the ones before it leaves no alias in it.
    let during = "var late = { toString: function () { XMPMeta.deleteNamespace(NS); return 'format'; } }, message;
        try { XMPMeta.registerAlias(NS, 'a', DC, late); } catch (e) { message = e.message; } message + '|' + XMPMeta.dumpAliases()";
    assert_eq!(text(during), "XMPMeta.registerAlias: the namespace http://example.com/ns/ is not registered|");
    assert_eq!(
        error("XMPMeta.deleteNamespace(DC)"),
        "Error: XMPMeta.deleteNamespace: the namespace http://purl.org/dc/elements/1.1/ cannot be deleted"
    );
}

#[test]
fn a_packet_is_written_and_read_as_bytes() {
    let start = "m.setProperty(DC, 'format', 'caf\\u00E9 \\u20AC'); var omit = XMPConst.SERIALIZE_OMIT_PACKET_WRAPPER;
        function format(bytes) { return new XMPMeta(bytes).getProperty(DC, 'format').value === 'caf\\u00E9 \\u20AC'; }
        function utf16(s, big, mark) {
            var bytes = [];
            for (var n = mark ? -1 : 0; n < s.length; n++) {
                var c = n < 0 ? 0xFEFF : s.charCodeAt(n);
                bytes.push(big ? c >> 8 : c & 255, big ? c & 255 : c >> 8);
            }
            return bytes;
        }";
    holds(&format!("{start} var bytes = m.serializeToArray(); format(bytes) && bytes[0] === 60 && bytes.length > m.serialize().length"));
    holds(&format!("{start} format([0xEF, 0xBB, 0xBF].concat(m.serializeToArray(omit)))"));
    holds(&format!(
        "{start} var s = m.serialize(omit); format(utf16(s, true, true)) && format(utf16(s, false, true)) && format(utf16(s, true, false)) && format(utf16(s, false, false))"
    ));
    holds("m.setProperty(DC, 'format', 'f'); m.dumpObject() === m.serialize(XMPConst.SERIALIZE_OMIT_PACKET_WRAPPER)");
    assert_eq!(error("new XMPMeta([60, 300])"), "RangeError: XMPMeta: a packet's bytes are whole numbers from 0 to 255");
    assert_eq!(error("new XMPMeta([60, 'a'])"), "RangeError: XMPMeta: a packet's bytes are whole numbers from 0 to 255");
    for bytes in ["[]", "[60, 0xC3, 40]", "[0xFE, 0xFF, 0]", "[0xFE, 0xFF, 0xD8, 0]"] {
        assert_eq!(error(&format!("new XMPMeta({bytes})")), "Error: XMPMeta: the XMP packet is not well-formed XMP", "{bytes}");
    }
}

#[test]
fn format_info_names_what_a_format_takes() {
    let info = text(
        "var xml = XMPConst.HANDLER_CAN_INJECT_XMP | XMPConst.HANDLER_CAN_EXPAND | XMPConst.HANDLER_ALLOWS_ONLY_XMP |
             XMPConst.HANDLER_RETURNS_RAW_PACKETS | XMPConst.HANDLER_ALLOWS_SAFE_UPDATE;
         [XMPFile.getFormatInfo(XMPConst.FILE_XML) === xml, XMPFile.getFormatInfo(XMPConst.FILE_TEXT), XMPFile.getFormatInfo(XMPConst.FILE_UNKNOWN),
          XMPFile.getFormatInfo(1)].join('|')",
    );
    assert_eq!(info, "true|96|0|0");
}
