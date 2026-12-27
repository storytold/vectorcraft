//! The strings, numbers and booleans `getProperty` and `setProperty` convert with a value type.

use proptest::prelude::*;

use super::string;
use crate::JsValue;

/// The most characters the text of a number or a boolean holds.
const MAX_TEXT: usize = 1024;

const SETUP: &str = "var NS = 'http://example.com/ns/', m = new XMPMeta(); XMPMeta.registerNamespace(NS, 'ex');
    function thrown(f) { try { f(); return 'no error'; } catch (e) { return e.name + ': ' + e.message; } }
    function put(v, type) { m.setProperty(NS, 'a', v, 0, type); return m.getProperty(NS, 'a').value; }
    function got(stored, type) { m.setProperty(NS, 'a', stored); var v = m.getProperty(NS, 'a', type).value; return typeof v + ' ' + v; }
";

fn text(src: &str) -> String {
    string(&format!("{SETUP}String({src})"))
}

fn error(src: &str) -> String {
    text(&format!("thrown(function () {{ {src} }})"))
}

#[test]
fn a_constant_and_its_text_give_the_same_type_and_a_script_cannot_change_it() {
    let cases = [("STRING", "string", "string 1"), ("INTEGER", "integer", "number 1"), ("NUMBER", "number", "number 1")];
    for (constant, value, read) in cases {
        let src =
            format!("(XMPConst.{constant} = 'xmpdate', delete XMPConst.{constant}, [got('1', XMPConst.{constant}), got('1', '{value}')].join('|'))");
        assert_eq!(text(&src), format!("{read}|{read}"), "{constant}");
    }
    let src = "(XMPConst.BOOLEAN = 'string', [got('True', XMPConst.BOOLEAN), got('True', 'boolean')].join('|'))";
    assert_eq!(text(src), "boolean true|boolean true");
}

#[test]
fn a_value_is_stored_as_xmp_writes_its_type() {
    let cases = [
        ("5", "INTEGER", "5"),
        ("-0", "INTEGER", "0"),
        ("9007199254740991", "INTEGER", "9007199254740991"),
        ("-9007199254740991", "INTEGER", "-9007199254740991"),
        ("'+007'", "INTEGER", "7"),
        ("new Number(12)", "INTEGER", "12"),
        ("new String('12')", "INTEGER", "12"),
        ("1.5", "NUMBER", "1.5"),
        ("-0", "NUMBER", "0"),
        ("1e21", "NUMBER", "1000000000000000000000"),
        ("-2.5e-7", "NUMBER", "-0.00000025"),
        ("'2.50'", "NUMBER", "2.5"),
        ("'.5'", "NUMBER", "0.5"),
        ("'1E3'", "NUMBER", "1000"),
        ("'0.0e5'", "NUMBER", "0"),
        ("'9007199254740993'", "NUMBER", "9007199254740992"),
        ("true", "BOOLEAN", "True"),
        ("false", "BOOLEAN", "False"),
        ("'TRUE'", "BOOLEAN", "True"),
        ("'false'", "BOOLEAN", "False"),
        ("new Boolean(false)", "BOOLEAN", "False"),
        ("' 5 '", "STRING", " 5 "),
        ("5", "STRING", "5"),
        ("true", "STRING", "true"),
    ];
    for (value, value_type, stored) in cases {
        assert_eq!(text(&format!("put({value}, XMPConst.{value_type})")), stored, "{value} {value_type}");
    }
}

#[test]
fn a_property_is_read_as_the_type_asked_for() {
    let cases = [
        ("42", "INTEGER", "number 42"),
        ("+042", "INTEGER", "number 42"),
        ("-0", "INTEGER", "number 0"),
        ("-9007199254740991", "INTEGER", "number -9007199254740991"),
        ("-1.25", "NUMBER", "number -1.25"),
        ("+.5", "NUMBER", "number 0.5"),
        ("1e-7", "NUMBER", "number 1e-7"),
        ("7", "NUMBER", "number 7"),
        ("True", "BOOLEAN", "boolean true"),
        ("False", "BOOLEAN", "boolean false"),
        ("true", "BOOLEAN", "boolean true"),
        ("42", "STRING", "string 42"),
        ("", "STRING", "string "),
    ];
    for (stored, value_type, read) in cases {
        assert_eq!(text(&format!("got('{stored}', XMPConst.{value_type})")), read, "{stored} {value_type}");
    }
    // Negative zero is read as 0.
    for value_type in ["INTEGER", "NUMBER"] {
        assert_eq!(text(&format!("1 / (m.setProperty(NS, 'a', '-0'), m.getProperty(NS, 'a', XMPConst.{value_type}).value)")), "Infinity");
    }
}

#[test]
fn a_value_written_with_a_type_reads_back_from_the_packet() {
    let cases = [
        ("-12", "INTEGER"),
        ("9007199254740991", "INTEGER"),
        ("0.1", "NUMBER"),
        ("Number.MAX_VALUE", "NUMBER"),
        ("Number.MIN_VALUE", "NUMBER"),
        ("true", "BOOLEAN"),
        ("false", "BOOLEAN"),
        ("'a & b'", "STRING"),
    ];
    for (value, value_type) in cases {
        // The type is also taken in the place of the options.
        for order in [format!("0, XMPConst.{value_type}"), format!("XMPConst.{value_type}")] {
            let src = format!(
                "(function () {{ m.setProperty(NS, 'a', {value}, {order});
                 return new XMPMeta(m.serialize()).getProperty(NS, 'a', XMPConst.{value_type}).value === {value}; }})()"
            );
            assert_eq!(text(&src), "true", "{value} {order}");
        }
    }
}

#[test]
fn a_property_without_a_value_type_is_read_and_stored_as_text() {
    for left_out in ["", ", undefined", ", null"] {
        let src = format!(
            "(function () {{ m.setProperty(NS, 'a', true, 0{left_out}); var v = m.getProperty(NS, 'a'{left_out}).value; return typeof v + ' ' + v; }})()"
        );
        assert_eq!(text(&src), "string true", "{left_out}");
    }
}

#[test]
fn a_text_that_is_not_of_the_type_throws_and_changes_nothing() {
    let whole = "is not a whole number";
    let exact = "is outside the whole numbers a script holds exactly";
    let number = "is not a number";
    let finite = "is not a finite number";
    let small = "is too close to 0 for a script's number to hold";
    let boolean = "is not True or False";
    let cases = [
        ("", "INTEGER", whole),
        ("-", "INTEGER", whole),
        ("5 ", "INTEGER", whole),
        ("5px", "INTEGER", whole),
        ("5.0", "INTEGER", whole),
        ("1e3", "INTEGER", whole),
        ("0x10", "INTEGER", whole),
        ("9007199254740992", "INTEGER", exact),
        ("-9007199254740992", "INTEGER", exact),
        ("99999999999999999999", "INTEGER", exact),
        ("", "NUMBER", number),
        ("1.5cm", "NUMBER", number),
        (" 1", "NUMBER", number),
        ("1,5", "NUMBER", number),
        ("0x10", "NUMBER", number),
        ("NaN", "NUMBER", number),
        ("Infinity", "NUMBER", number),
        ("inf", "NUMBER", number),
        ("1e999", "NUMBER", finite),
        ("1e-400", "NUMBER", small),
        ("-0.5E-400", "NUMBER", small),
        ("", "BOOLEAN", boolean),
        ("1", "BOOLEAN", boolean),
        ("yes", "BOOLEAN", boolean),
        ("True ", "BOOLEAN", boolean),
    ];
    for (given, value_type, why) in cases {
        let read = error(&format!("m.setProperty(NS, 'a', '{given}'); m.getProperty(NS, 'a', XMPConst.{value_type})"));
        assert_eq!(read, format!("RangeError: XMPMeta.getProperty: \"{given}\" {why}"), "{value_type}");
        let src = format!(
            "(function () {{ m.setProperty(NS, 'a', 'kept'); var e = thrown(function () {{ put('{given}', XMPConst.{value_type}); }});
             return e + '|' + m.getProperty(NS, 'a'); }})()"
        );
        assert_eq!(text(&src), format!("RangeError: XMPMeta.setProperty: \"{given}\" {why}|kept"), "{value_type}");
    }
}

#[test]
fn a_value_that_is_not_of_the_type_throws() {
    let cases = [
        ("1.5", "INTEGER", "RangeError: XMPMeta.setProperty: 1.5 is not a whole number"),
        ("NaN", "INTEGER", "RangeError: XMPMeta.setProperty: NaN is not a whole number"),
        ("Infinity", "INTEGER", "RangeError: XMPMeta.setProperty: Infinity is not a whole number"),
        ("9007199254740992", "INTEGER", "RangeError: XMPMeta.setProperty: 9007199254740992 is outside the whole numbers a script holds exactly"),
        ("-1e300", "INTEGER", "RangeError: XMPMeta.setProperty: -1e+300 is outside the whole numbers a script holds exactly"),
        ("NaN", "NUMBER", "RangeError: XMPMeta.setProperty: NaN is not a finite number"),
        ("-Infinity", "NUMBER", "RangeError: XMPMeta.setProperty: -Infinity is not a finite number"),
    ];
    for (value, value_type, thrown) in cases {
        assert_eq!(error(&format!("put({value}, XMPConst.{value_type})")), thrown, "{value} {value_type}");
    }
    for value in ["null", "undefined", "{}", "[5]", "new Date(0)"] {
        for value_type in ["INTEGER", "NUMBER"] {
            let e = error(&format!("put({value}, XMPConst.{value_type})"));
            assert_eq!(e, "TypeError: XMPMeta.setProperty: the value is not a number or a string", "{value} {value_type}");
        }
        let e = error(&format!("put({value}, XMPConst.BOOLEAN)"));
        assert_eq!(e, "TypeError: XMPMeta.setProperty: the value is not a boolean or a string", "{value}");
    }
    assert_eq!(error("put(true, XMPConst.NUMBER)"), "TypeError: XMPMeta.setProperty: the value is not a number or a string");
    assert_eq!(error("put(1, XMPConst.BOOLEAN)"), "TypeError: XMPMeta.setProperty: the value is not a boolean or a string");
}

#[test]
fn an_argument_that_is_no_value_type_throws() {
    for given in ["'text'", "'Integer'", "''", "5", "{}", "new Array(5000).join('integer')"] {
        let set = error(&format!("m.setProperty(NS, 'a', '1', 0, {given})"));
        assert_eq!(set, "RangeError: XMPMeta.setProperty: the value type is not one of those of XMPConst", "{given}");
        let get = error(&format!("m.getProperty(NS, 'a', {given})"));
        assert_eq!(get, "RangeError: XMPMeta.getProperty: the value type is not one of those of XMPConst", "{given}");
    }
    for value_type in ["STRING", "INTEGER", "NUMBER", "BOOLEAN"] {
        let options = error(&format!("m.setProperty(NS, 'a', '1', XMPConst.PROP_IS_ARRAY, XMPConst.{value_type})"));
        assert_eq!(options, "RangeError: XMPMeta.setProperty: the value 0x200 is not available yet", "{value_type}");
    }
}

#[test]
fn a_type_reaches_items_and_fields_and_refuses_what_has_no_value() {
    let src = "(function () {
        m.appendArrayItem(NS, 'list', 0, '7', XMPConst.ARRAY_IS_ORDERED);
        m.setProperty(NS, 'list[1]', 8, 0, XMPConst.INTEGER);
        m.setStructField(NS, 'job', NS, 'done', 'False');
        m.setProperty(NS, 'job/ex:size', 2.5, 0, XMPConst.NUMBER);
        return [m.getProperty(NS, 'list[1]', 'integer').value + 1, m.getProperty(NS, 'job/ex:done', 'boolean').value === false,
            m.getProperty(NS, 'job/ex:size', 'number').value + 1, m.getProperty(NS, 'none', 'number')].join('|');
    })()";
    assert_eq!(text(src), "9|true|3.5|");
    for value_type in ["STRING", "INTEGER", "NUMBER", "BOOLEAN"] {
        for (make, name) in
            [("m.appendArrayItem(NS, 'list', 0, '7', XMPConst.ARRAY_IS_ORDERED)", "list"), ("m.setStructField(NS, 'job', NS, 'done', '1')", "job")]
        {
            let e = error(&format!("{make}; m.getProperty(NS, '{name}', XMPConst.{value_type})"));
            assert_eq!(e, format!("Error: XMPMeta.getProperty: {name} is not a simple property"), "{value_type}");
        }
    }
}

#[test]
fn the_typed_value_of_a_property_is_enumerable_read_only_and_written_as_text() {
    let src = "(function () { put(false, 'boolean'); var p = m.getProperty(NS, 'a', 'boolean');
         p.value = 5; var removed = delete p.value; return [removed, p.value === false, p, p.path, p.propertyIsEnumerable('value')].join('|'); })()";
    assert_eq!(text(src), "false|true|false|a|true");
}

#[test]
fn a_text_too_long_for_a_number_throws() {
    let longest = format!("new Array({MAX_TEXT}).join('0') + '1'");
    let longer = format!("new Array({MAX_TEXT} + 1).join('0') + '1'");
    for value_type in ["INTEGER", "NUMBER"] {
        assert_eq!(text(&format!("put({longest}, XMPConst.{value_type})")), "1", "{value_type}");
        assert_eq!(text(&format!("got({longest}, XMPConst.{value_type})")), "number 1", "{value_type}");
    }
    for value_type in ["INTEGER", "NUMBER", "BOOLEAN"] {
        for (call, member) in [("put", "setProperty"), ("got", "getProperty")] {
            let e = error(&format!("{call}({longer}, XMPConst.{value_type})"));
            assert_eq!(e, format!("RangeError: XMPMeta.{member}: the text of a number or a boolean holds at most {MAX_TEXT} characters"));
        }
    }
    let shown = error("put(new Array(1001).join('x'), XMPConst.INTEGER)");
    assert_eq!(shown, format!("RangeError: XMPMeta.setProperty: \"{}…\" is not a whole number", "x".repeat(200)));
}

/// The number `src` gives for `m`, whose property `a` has the value `x` stored with the type `value_type`.
fn round_trip(x: f64, value_type: &str) -> JsValue {
    let src = format!("{SETUP}put({x:e}, XMPConst.{value_type}); m.getProperty(NS, 'a', XMPConst.{value_type}).value");
    super::run(&src)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn any_finite_number_reads_back_equal(x in any::<f64>().prop_filter("finite", |x| x.is_finite())) {
        prop_assert_eq!(round_trip(x, "NUMBER"), JsValue::Number(x));
    }

    #[test]
    fn any_exact_whole_number_reads_back_equal(n in -9_007_199_254_740_991i64..=9_007_199_254_740_991) {
        prop_assert_eq!(round_trip(n as f64, "INTEGER"), JsValue::Number(n as f64));
    }
}
