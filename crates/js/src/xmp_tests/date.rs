//! `XMPDateTime`, and the date values `getProperty` and `setProperty` read and write.

use proptest::prelude::*;

use super::realm;
use crate::xmp::date::{DateTime, Field, MAX_TEXT, Zone};
use crate::{JsValue, Limits, Realm};

const HOUR: f64 = 3_600_000.0;

/// 2021-07-01T00:00Z, when [`zoned`] changes from an hour to two hours east of UTC.
const SUMMER: f64 = 1_625_097_600_000.0;

const SETUP: &str = "new ExternalObject('lib:AdobeXMPScript'); var D = XMPDateTime, XMP = XMPConst.NS_XMP, m = new XMPMeta();
    function parts(d) { return [d.year, d.month, d.day, d.hour, d.minute, d.second, d.nanosecond, d.tzSign, d.tzHour, d.tzMinute].join(' '); }
    function thrown(f) { try { f(); return 'no error'; } catch (e) { return e.name + ': ' + e.message; } }
";

/// A realm whose local time is an hour east of UTC, and two hours from [`SUMMER`] on.
fn zoned() -> Realm {
    let mut r = realm();
    r.set_time_zone(|utc| if utc >= SUMMER { 2.0 * HOUR } else { HOUR });
    r
}

fn text_in(mut r: Realm, src: &str) -> String {
    match r.run(&format!("{SETUP}String({src})")) {
        Ok(JsValue::String(s)) => s,
        other => panic!("{src}: {other:?}"),
    }
}

fn text(src: &str) -> String {
    text_in(zoned(), src)
}

fn error(src: &str) -> String {
    text(&format!("thrown(function () {{ {src} }})"))
}

#[test]
fn each_form_of_a_date_is_read_into_its_parts_and_written_back() {
    let cases = [
        ("2007", "2007 0 0 0 0 0 0 0 0 0", "2007"),
        ("2007-04", "2007 4 0 0 0 0 0 0 0 0", "2007-04"),
        ("2007-04-10", "2007 4 10 0 0 0 0 0 0 0", "2007-04-10"),
        ("2007-04-10T17:54", "2007 4 10 17 54 0 0 0 0 0", "2007-04-10T17:54:00"),
        ("2007-04-10T17:54Z", "2007 4 10 17 54 0 0 0 0 0", "2007-04-10T17:54:00Z"),
        ("2007-04-10T17:54:50+01:00", "2007 4 10 17 54 50 0 1 1 0", "2007-04-10T17:54:50+01:00"),
        ("2007-04-10T17:54:50.5-09:30", "2007 4 10 17 54 50 500000000 -1 9 30", "2007-04-10T17:54:50.5-09:30"),
        ("2007-04-10T17:54:50.000000001", "2007 4 10 17 54 50 1 0 0 0", "2007-04-10T17:54:50.000000001"),
        ("2007-04-10T17:54:50.1234567899Z", "2007 4 10 17 54 50 123456789 0 0 0", "2007-04-10T17:54:50.123456789Z"),
        ("0000-01-01T00:00:00Z", "0 1 1 0 0 0 0 0 0 0", "0000-01-01T00:00:00Z"),
        ("9999-12-31T23:59:59.999999999+23:59", "9999 12 31 23 59 59 999999999 1 23 59", "9999-12-31T23:59:59.999999999+23:59"),
        ("2024-02-29", "2024 2 29 0 0 0 0 0 0 0", "2024-02-29"),
    ];
    for (given, parts, written) in cases {
        assert_eq!(text(&format!("parts(new D('{given}'))")), parts, "{given}");
        assert_eq!(text(&format!("new D('{given}')")), written, "{given}");
        assert_eq!(DateTime::parse(written).map(|d| d.text()), Some(Ok(written.to_owned())), "{given}");
    }
}

#[test]
fn text_that_is_not_a_date_throws() {
    let texts = [
        "",
        "today",
        "207",
        "20070",
        "-2007",
        "2007-",
        "2007-4",
        "2007-00",
        "2007-13",
        "2007-04-00",
        "2007-04-31",
        "2023-02-29",
        "20070410",
        "2007-04-10 17:54",
        "2007-04-10T",
        "2007-04-10T17",
        "2007-04-10T24:00",
        "2007-04-10T17:60",
        "2007-04-10T17:54:60",
        "2007-04-10T17:54:",
        "2007-04-10T17:54:50.",
        "2007-04-10T17:54:50,5",
        "2007-04-10T17:54z",
        "2007-04-10T17:54Z ",
        " 2007",
        "2007-04-10T17:54+01",
        "2007-04-10T17:54+0100",
        "2007-04-10T17:54+24:00",
        "2007-04-10T17:54+01:60",
        "2007-04-10T17:54+01:00Z",
        "2007-04Z",
        "2007-04-10Z",
        "\u{662}007",
    ];
    for given in texts {
        assert_eq!(DateTime::parse(given), None, "{given:?}");
        let e = error(&format!("new D({given:?})"));
        assert_eq!(e, format!("RangeError: XMPDateTime: {given} is not a date in the ISO 8601 form XMP uses"));
    }
}

#[test]
fn the_constructor_takes_nothing_a_date_or_a_text() {
    assert_eq!(text("parts(new D())"), "0 0 0 0 0 0 0 0 0 0");
    assert_eq!(text("new D(undefined)"), "0000");
    assert_eq!(text("new D(new Date(Date.UTC(2021, 0, 31, 23, 30, 5, 7)))"), "2021-02-01T00:30:05.007+01:00");
    assert_eq!(text("new D(new Date(Date.UTC(2021, 6, 1)))"), "2021-07-01T02:00:00+02:00");
    assert_eq!(text("new D(new Date(-1))"), "1970-01-01T00:59:59.999+01:00");
    assert_eq!(text_in(realm(), "new D(new Date(0))"), "1970-01-01T00:00:00Z");
    assert_eq!(text("new D() instanceof XMPDateTime"), "true");
    assert_eq!(text("(function () { var a = new D('2020-05'), b = new D(a); b.month = 6; return a + ' ' + b; })()"), "2020-05 2020-06");
    let wrong = "TypeError: XMPDateTime: the value is not an XMPDateTime, a Date or a string";
    for given in ["null", "2007", "true", "{}", "[]", "new String('2007')"] {
        assert_eq!(error(&format!("new D({given})")), wrong, "{given}");
    }
    assert_eq!(error("new D(new Date(NaN))"), "RangeError: XMPDateTime: the Date is not valid");
    for ms in ["Date.UTC(10000, 0, 1)", "Date.UTC(9999, 11, 31, 23)", "-8.64e15"] {
        assert_eq!(error(&format!("new D(new Date({ms}))")), "RangeError: XMPDateTime: the year is not from 0 to 9999", "{ms}");
    }
    assert_eq!(error("new D(new Array(66).join('2'))"), format!("RangeError: XMPDateTime: the text of a date holds at most {MAX_TEXT} characters"));
}

#[test]
fn a_field_takes_whole_numbers_and_keeps_them_in_its_range() {
    let cases = [
        ("year", 0, 9999),
        ("month", 1, 12),
        ("day", 1, 31),
        ("hour", 0, 23),
        ("minute", 0, 59),
        ("second", 0, 59),
        ("nanosecond", 0, 999_999_999),
        ("tzSign", -1, 1),
        ("tzHour", 0, 23),
        ("tzMinute", 0, 59),
    ];
    for (name, least, most) in cases {
        let set = |n: &str| text(&format!("(function () {{ var d = new D('2020-01-05T06:07:08+01:02'); d.{name} = {n}; return d.{name}; }})()"));
        assert_eq!(set("-Infinity"), least.to_string(), "{name}");
        assert_eq!(set(&(least - 1).to_string()), least.to_string(), "{name}");
        assert_eq!(set(&least.to_string()), least.to_string(), "{name}");
        assert_eq!(set(&most.to_string()), most.to_string(), "{name}");
        assert_eq!(set(&(most + 1).to_string()), most.to_string(), "{name}");
        assert_eq!(set("1e300"), most.to_string(), "{name}");
        for wrong in ["'5'", "null", "undefined", "true", "NaN", "{}"] {
            let e = error(&format!("new D('2020').{name} = {wrong}"));
            assert_eq!(e, format!("TypeError: XMPDateTime.{name}: the value is not a number"), "{wrong}");
        }
        assert_eq!(error(&format!("new D('2020').{name} = 1.5")), format!("RangeError: XMPDateTime.{name}: the value is not a whole number"));
    }
    let seen = "(function () { var names = []; for (var n in new D()) names.push(n); return names.join(' '); })()";
    assert_eq!(text(seen), "year month day hour minute second nanosecond tzSign tzHour tzMinute");
}

#[test]
fn setting_a_part_adds_the_larger_parts_its_text_needs() {
    let cases = [
        ("2020", "month = 3", "2020-03"),
        ("2020", "day = 9", "2020-01-09"),
        ("2020-03", "minute = 5", "2020-03-01T00:05:00"),
        ("2020-03-09", "nanosecond = 120", "2020-03-09T00:00:00.00000012"),
        ("2020", "tzSign = 0", "2020-01-01T00:00:00Z"),
        ("2020-03-09T01:02:03-04:05", "tzSign = 0", "2020-03-09T01:02:03Z"),
        ("2020-03-09T01:02:03-04:05", "tzSign = 1", "2020-03-09T01:02:03+04:05"),
        ("2020-03-09T01:02:03-00:00", "tzHour = 7", "2020-03-09T01:02:03-07:00"),
        ("2020-03-09T01:02Z", "year = 7", "0007-03-09T01:02:00Z"),
    ];
    for (given, change, written) in cases {
        assert_eq!(text(&format!("(function () {{ var d = new D('{given}'); d.{change}; return d; }})()")), written, "{given}, {change}");
    }
}

/// The fields can hold a day the month does not have for as long as a script sets them.
#[test]
fn a_value_that_is_no_date_throws_when_it_is_used_and_can_be_mended() {
    let uses = [
        ("d.toString()", "XMPDateTime.toString"),
        ("d.compareTo(new D())", "XMPDateTime.compareTo"),
        ("new D().compareTo(d)", "XMPDateTime.compareTo"),
        ("d.convertToLocalTime()", "XMPDateTime.convertToLocalTime"),
        ("d.convertToUTCTime()", "XMPDateTime.convertToUTCTime"),
        ("d.getDate()", "XMPDateTime.getDate"),
        ("m.setProperty(XMP, 'ModifyDate', d, 0, XMPConst.XMPDATE)", "XMPMeta.setProperty"),
    ];
    for (call, what) in uses {
        let day = error(&format!("var d = new D('2020-03-31'); d.month = 2; {call}"));
        assert_eq!(day, format!("RangeError: {what}: the month has no such day"), "{call}");
        let sign = error(&format!("var d = new D('2020-03-31T00:00Z'); d.tzHour = 2; {call}"));
        assert_eq!(sign, format!("RangeError: {what}: the time zone offset has a tzSign of 0"), "{call}");
    }
    let local = error("var d = new D('2020-03-31'); d.month = 2; d.setLocalTimeZone()");
    assert_eq!(local, "RangeError: XMPDateTime.setLocalTimeZone: the month has no such day");
    assert_eq!(text("(function () { var d = new D('2020-03-31'); d.month = 2; d.day = 29; return d; })()"), "2020-02-29");
    let replaced = "(function () { var d = new D('2020-03-31T05:00Z'); d.tzHour = 2; d.setLocalTimeZone(); return d; })()";
    assert_eq!(text(replaced), "2020-03-31T05:00:00+01:00");
}

fn after(given: &str, call: &str) -> String {
    text(&format!("(function () {{ var d = new D('{given}'), r = d.{call}(); return r === undefined ? d : 'returned ' + r; }})()"))
}

#[test]
fn converting_keeps_the_instant_and_the_parts_of_a_second() {
    let cases = [
        ("2021-01-01T00:30:15.25+05:45", "2020-12-31T18:45:15.25Z", "2020-12-31T19:45:15.25+01:00"),
        ("2021-06-30T23:59:59.999999999Z", "2021-06-30T23:59:59.999999999Z", "2021-07-01T00:59:59.999999999+01:00"),
        ("2021-07-01T00:00Z", "2021-07-01T00:00:00Z", "2021-07-01T02:00:00+02:00"),
        ("2021-07-02T10:00", "2021-07-02T08:00:00Z", "2021-07-02T10:00:00+02:00"),
        ("2021-01-02", "2021-01-01T23:00:00Z", "2021-01-02T00:00:00+01:00"),
        ("0000-01-01T00:00-23:59", "0000-01-01T23:59:00Z", "0000-01-02T00:59:00+01:00"),
        ("9999-12-31T23:59:59+23:59", "9999-12-31T00:00:59Z", "9999-12-31T02:00:59+02:00"),
    ];
    for (given, utc, local) in cases {
        assert_eq!(after(given, "convertToUTCTime"), utc, "{given}");
        assert_eq!(after(given, "convertToLocalTime"), local, "{given}");
    }
}

/// A host's clocks can change inside a minute, here from UTC to an hour east of it at 30.5 seconds.
#[test]
fn a_change_of_offset_inside_a_minute_is_seen_to_the_millisecond() {
    let run = |src: &str| {
        let mut r = realm();
        r.set_time_zone(|utc| if utc >= 30_500.0 { HOUR } else { 0.0 });
        text_in(r, src)
    };
    let after = |given: &str, call: &str| run(&format!("(function () {{ var d = new D('{given}'); d.{call}(); return d; }})()"));
    let cases = [
        ("convertToLocalTime", "1970-01-01T00:00:30.499999999Z", "1970-01-01T00:00:30.499999999Z"),
        ("convertToLocalTime", "1970-01-01T00:00:30.5Z", "1970-01-01T01:00:30.5+01:00"),
        ("convertToLocalTime", "1970-01-01T00:00:45Z", "1970-01-01T01:00:45+01:00"),
        ("convertToUTCTime", "1970-01-01T00:00:30.499", "1970-01-01T00:00:30.499Z"),
        ("convertToUTCTime", "1970-01-01T01:00:30.5", "1970-01-01T00:00:30.5Z"),
        ("setLocalTimeZone", "1970-01-01T00:00:30.499-08:00", "1970-01-01T00:00:30.499Z"),
        ("setLocalTimeZone", "1970-01-01T01:00:30.5-08:00", "1970-01-01T01:00:30.5+01:00"),
    ];
    for (call, given, expected) in cases {
        assert_eq!(after(given, call), expected, "{call}, {given}");
    }
    assert_eq!(run("new D(new Date(45000))"), "1970-01-01T01:00:45+01:00");
    assert_eq!(run("new D('1970-01-01T01:00:45').getDate().getTime()"), "45000");
    assert_eq!(run("new D('1970-01-01T01:00:45').compareTo(new D('1970-01-01T00:00:45Z'))"), "0");
}

#[test]
fn a_conversion_past_the_years_throws_and_changes_nothing() {
    for (given, call) in [
        ("0000-01-01T00:00:00+00:01", "convertToUTCTime"),
        ("9999-12-31T23:59:59-00:01", "convertToUTCTime"),
        ("9999-12-31T23:30:00Z", "convertToLocalTime"),
    ] {
        let src = format!("(function () {{ var d = new D('{given}'); return thrown(function () {{ d.{call}(); }}) + ' ' + d; }})()");
        assert_eq!(text(&src), format!("RangeError: XMPDateTime.{call}: the year is not from 0 to 9999 {given}"));
    }
}

#[test]
fn the_local_time_zone_replaces_the_zone_alone() {
    assert_eq!(after("2021-01-05T10:20:30.5-08:00", "setLocalTimeZone"), "2021-01-05T10:20:30.5+01:00");
    assert_eq!(after("2021-07-05T10:20:30Z", "setLocalTimeZone"), "2021-07-05T10:20:30+02:00");
    assert_eq!(after("2021-07-05", "setLocalTimeZone"), "2021-07-05T00:00:00+02:00");
    for (offset, zone) in [
        (-9.5 * HOUR, "-09:30"),
        (24.0 * HOUR - 1.0, "+23:59"),
        (1.0 - 24.0 * HOUR, "-23:59"),
        (1_172_000.0, "+00:20"),
        (20_000.0, "Z"),
        (f64::NAN, "Z"),
        (24.0 * HOUR, "Z"),
    ] {
        let mut r = realm();
        r.set_time_zone(move |_| offset);
        let src = "(function () { var d = new D('2021-07-05T10:20Z'); d.setLocalTimeZone(); return d; })()";
        assert_eq!(text_in(r, src), format!("2021-07-05T10:20:00{zone}"), "{offset}");
    }
}

#[test]
fn a_date_gives_the_time_value_of_its_instant_to_the_millisecond() {
    let cases = [
        ("1970-01-01T00:00:00Z", "0"),
        ("1970-01-01T00:00:01.0029999+00:00", "1002"),
        ("1969-12-31T23:59:59.9999Z", "-1"),
        ("2021-07-02T10:00", "1625212800000"),
        ("2021-01-02", "1609542000000"),
        ("9999-12-31T23:59:59.999-23:59", "253402387139999"),
    ];
    for (given, ms) in cases {
        assert_eq!(text(&format!("new D('{given}').getDate().getTime()")), ms, "{given}");
    }
    assert_eq!(text("new D('2020').getDate() instanceof Date"), "true");
    assert_eq!(text("new D(new D('2021-03-04T05:06:07.089-01:00').getDate())"), "2021-03-04T07:06:07.089+01:00");
}

#[test]
fn dates_are_compared_by_their_instants() {
    let cases = [
        ("2021-01-01T00:00Z", "2021-01-01T01:00+01:00", "0"),
        ("2021-01-01T00:00+01:00", "2021-01-01T00:00Z", "-1"),
        ("2021-01-01T00:00:00.000000002Z", "2021-01-01T00:00:00.000000001Z", "1"),
        ("2021-01-01T00:00:01Z", "2021-01-01T00:00:00.9Z", "1"),
        ("2021", "2021-01-01T00:00:00", "0"),
        ("2021-02", "2021-01-31", "1"),
        ("2021-01-01T01:00", "2021-01-01T00:00Z", "0"),
        ("2021-07-02T02:00", "2021-07-02T00:00Z", "0"),
        // The clocks skip from 01:00 to 02:00, and the first of these is the later instant, 00:50Z and 00:10Z.
        ("2021-07-01T01:50", "2021-07-01T02:10", "-1"),
    ];
    for (a, b, order) in cases {
        assert_eq!(text(&format!("new D('{a}').compareTo(new D('{b}'))")), order, "{a} {b}");
        assert_eq!(text(&format!("-new D('{b}').compareTo(new D('{a}'))")), order, "{b} {a}");
    }
    for wrong in ["", "null", "'2021'", "new Date(0)"] {
        let e = error(&format!("new D('2021').compareTo({wrong})"));
        assert_eq!(e, "TypeError: XMPDateTime.compareTo: the object is not an XMPDateTime object", "{wrong}");
    }
}

#[test]
fn a_member_refuses_another_object() {
    for name in ["compareTo", "convertToLocalTime", "convertToUTCTime", "getDate", "setLocalTimeZone", "toString"] {
        let e = error(&format!("D.prototype.{name}.call({{}})"));
        assert_eq!(e, format!("TypeError: XMPDateTime.{name}: the object is not an XMPDateTime object"));
    }
    assert_eq!(error("D.prototype.year"), "TypeError: XMPDateTime.year: the object is not an XMPDateTime object");
    assert_eq!(error("D.prototype.year = 5"), "TypeError: XMPDateTime.year: the object is not an XMPDateTime object");
}

#[test]
fn a_date_written_to_a_property_reads_back_equal() {
    for given in ["2007", "2007-04-10T17:54:50.000000001-09:30", "9999-12-31T23:59:59.999999999+23:59", "0000-01-01T00:00:00Z"] {
        for order in ["0, XMPConst.XMPDATE", "undefined, 'xmpdate'", "XMPConst.XMPDATE"] {
            let src = format!(
                "(function () {{ var d = new D('{given}'); m.setProperty(XMP, 'ModifyDate', d, {order});
                 var p = new XMPMeta(m.serialize()).getProperty(XMP, 'ModifyDate', XMPConst.XMPDATE);
                 return [p.value instanceof D, p.value.compareTo(d), p.value, p, p.path].join('|'); }})()"
            );
            assert_eq!(text(&src), format!("true|0|{given}|{given}|ModifyDate"), "{order}");
        }
    }
}

#[test]
fn the_date_value_type_takes_a_date_or_the_text_of_one() {
    let set = |value: &str| {
        text(&format!(
            "(function () {{ m.setProperty(XMP, 'ModifyDate', {value}, 0, XMPConst.XMPDATE); return m.getProperty(XMP, 'ModifyDate').value; }})()"
        ))
    };
    assert_eq!(set("new Date(0)"), "1970-01-01T01:00:00+01:00");
    assert_eq!(set("'2007-04-10T17:54Z'"), "2007-04-10T17:54:00Z");
    let wrong = "TypeError: XMPMeta.setProperty: the value is not an XMPDateTime, a Date or a string";
    for value in ["5", "null", "undefined", "{}"] {
        assert_eq!(error(&format!("m.setProperty(XMP, 'ModifyDate', {value}, 0, 'xmpdate')")), wrong, "{value}");
    }
    let src = "(function () { m.setProperty(XMP, 'ModifyDate', '2007'); var e = thrown(function () { m.setProperty(XMP, 'ModifyDate', 'soon', 0, 'xmpdate'); });
         return e + ' ' + m.getProperty(XMP, 'ModifyDate'); })()";
    assert_eq!(text(src), "RangeError: XMPMeta.setProperty: soon is not a date in the ISO 8601 form XMP uses 2007");
    let options = error("m.setProperty(XMP, 'ModifyDate', new D(), XMPConst.PROP_IS_ARRAY, 'xmpdate')");
    assert_eq!(options, "RangeError: XMPMeta.setProperty: the value 0x200 is not available yet");
    let other = error("m.setProperty(XMP, 'ModifyDate', '1', 0, 'integer')");
    assert_eq!(other, "RangeError: XMPMeta.setProperty: the value integer is not available yet");
    let other = error("m.getProperty(XMP, 'ModifyDate', 'integer')");
    assert_eq!(other, "RangeError: XMPMeta.getProperty: the value integer is not available yet");
}

#[test]
fn a_date_is_read_from_every_place_a_path_reaches() {
    let src = "(function () {
        XMPMeta.registerNamespace('http://example.com/ns/', 'ex'); var NS = 'http://example.com/ns/';
        m.appendArrayItem(NS, 'days', 0, new D('2001'), XMPConst.ARRAY_IS_ORDERED); m.appendArrayItem(NS, 'days', new D('2002-03'));
        m.setStructField(NS, 'job', NS, 'due', new D('2003-04-05'));
        m.setProperty(NS, 'job/ex:done', new D('2004-05-06T07:08Z'), 0, XMPConst.XMPDATE);
        return [m.getProperty(NS, 'days[1]', 'xmpdate').value.year, m.getProperty(NS, 'days[last()]', 'xmpdate').value.month,
            m.getProperty(NS, 'job/ex:due', 'xmpdate').value.day, m.getProperty(NS, 'job/ex:done', 'xmpdate').value.hour,
            m.getProperty(NS, 'none', 'xmpdate'), m.getProperty(NS, 'days[3]', 'xmpdate'),
            thrown(function () { m.getProperty(NS, 'days', 'xmpdate'); }), thrown(function () { m.getProperty(NS, 'job', 'xmpdate'); })].join('|');
    })()";
    let simple = |path: &str| format!("Error: XMPMeta.getProperty: {path} is not a simple property");
    assert_eq!(text(src), format!("2001|3|5|7|||{}|{}", simple("days"), simple("job")));
    let e = error("m.setProperty(XMP, 'Label', 'soon'); m.getProperty(XMP, 'Label', 'xmpdate')");
    assert_eq!(e, "RangeError: XMPMeta.getProperty: soon is not a date in the ISO 8601 form XMP uses");
}

#[test]
fn the_date_of_a_property_is_enumerable_and_read_only() {
    let src = "(function () { m.setProperty(XMP, 'ModifyDate', '2007-04'); var p = m.getProperty(XMP, 'ModifyDate', 'xmpdate');
         p.value = 5; var removed = delete p.value; return [removed, p.value instanceof D, p.value, p.propertyIsEnumerable('value')].join('|'); })()";
    assert_eq!(text(src), "false|true|2007-04|true");
}

#[test]
fn collections_at_each_reservation_keep_the_dates() {
    let mut r = Realm::with_options(crate::Options::default(), Limits::default());
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(true));
    let installed = r.define_external_object();
    let result = r.run(&format!(
        "{SETUP}m.setProperty(XMP, 'ModifyDate', new D('2007-04-10T17:54Z'), 0, 'xmpdate'); var p = m.getProperty(XMP, 'ModifyDate', 'xmpdate');
         [p.path, p, p.value instanceof D, p.value, new D(p.value.getDate())].join('|')"
    ));
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(false));
    installed.unwrap();
    assert_eq!(result.unwrap(), JsValue::String("ModifyDate|2007-04-10T17:54:00Z|true|2007-04-10T17:54:00Z|2007-04-10T17:54:00Z".into()));
}

fn date() -> impl Strategy<Value = DateTime> {
    let zone = prop_oneof![Just(Zone::UTC), (-1439i32..=1439).prop_map(|m| Zone::from_offset(f64::from(m) * 60_000.0))];
    // The minutes of the years 0 to 9999.
    (-1_036_120_320i64..4_223_371_680, 0..60i32, 0..1_000_000_000i32, zone)
        .prop_map(|(minutes, second, nanosecond, zone)| DateTime::at(minutes, second, nanosecond, zone).unwrap())
}

proptest! {
    #[test]
    fn any_date_reads_back_equal(date in date()) {
        prop_assert_eq!(DateTime::parse(&date.text().unwrap()), Some(date));
    }

    #[test]
    fn any_text_is_read_or_refused(s in "[0-9TZ:+. -]{0,40}") {
        if let Some(date) = DateTime::parse(&s) {
            prop_assert_eq!(Ok(date.get(Field::Year)), s[..4].parse::<i32>());
            prop_assert_eq!(DateTime::parse(&date.text().unwrap()), Some(date));
        }
    }
}
