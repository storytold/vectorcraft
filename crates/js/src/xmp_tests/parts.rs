//! The members of `XMPMeta` that reach inside a value: structure fields, qualifiers, iterators,
//! aliases, sorting, and packets as bytes.

use super::{realm, run, string, thrown, truth};
use crate::xmp::alias::{Alias, AliasForm, Aliases, Refused};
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
    holds(&format!("{packet} (m.getProperty(NS, 'list').options & XMPConst.PROP_IS_ARRAY) !== 0"));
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
        "{SETUP}{TREE} var it = m.iterator(), n = 0, p;
         while ((p = it.next()) !== null) {{
             var q = m.getProperty(p.namespace, p.path);
             if (q.value !== p.value || q.options !== p.options || q.path !== p.path) throw new Error(p.path);
             n++;
         }}
         it.next() === null && n"
    ));
    assert_eq!(count, JsValue::Number(10.0));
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
    assert_eq!(error("m.serializeToArray(0, 100)"), "Error: XMPMeta.serializeToArray padding is not available yet");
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
