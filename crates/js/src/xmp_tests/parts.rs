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

#[test]
fn a_deleted_namespace_takes_its_aliases_with_it() {
    let deleted = "XMPMeta.registerAlias(NS, 'kind', DC, 'format', 0); m.setProperty(NS, 'p', 'v');
        var out = [XMPMeta.dumpNamespaces().indexOf('ex: => http://example.com/ns/\\n') >= 0];
        XMPMeta.deleteNamespace(NS); XMPMeta.deleteNamespace(NS);
        out.push(XMPMeta.getNamespaceURI('ex'), XMPMeta.dumpNamespaces().indexOf('ex:') < 0, XMPMeta.dumpAliases() === '');
        try { m.serialize(); } catch (e) { out.push(e.message); }
        XMPMeta.registerNamespace(NS, 'again'); out.push(m.serialize().indexOf('<again:p>v</again:p>') > 0); out.join('|')";
    assert_eq!(text(deleted), "true||true|true|XMPMeta.serialize: the metadata uses a namespace that is not registered|true");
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
