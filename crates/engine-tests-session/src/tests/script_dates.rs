//! Local time in a script's `Date` and `XMPDateTime`: the session's offset, which is the computer's
//! time zone by default.

use serde_json::{Value, json};
use vectorcraft_engine::script::local_time::system;

use crate::*;

const HOUR: f64 = 3_600_000.0;

/// Local time five hours behind UTC, and four from 2026-03-08T07:00Z to 2026-11-01T06:00Z.
fn with_summer(utc: f64) -> f64 {
    if (1_772_953_200_000.0..1_793_512_800_000.0).contains(&utc) { -4.0 * HOUR } else { -5.0 * HOUR }
}

fn zoned() -> Session {
    let mut s = Session::new();
    s.script_local_offset = with_summer;
    s
}

fn log(s: &mut Session, source: &str) -> Value {
    s.execute("script.run", &json!({"source": source, "name": "t.jsx"})).unwrap()["log"].clone()
}

#[test]
fn a_date_shows_local_time_on_both_sides_of_a_clock_change() {
    let mut s = zoned();
    let got = log(
        &mut s,
        "var winter = new Date(Date.UTC(2026, 0, 15, 17)), summer = new Date(Date.UTC(2026, 6, 15, 17));\n\
         vc.log([winter.getHours(), winter.getUTCHours(), winter.getTimezoneOffset(), String(winter)]);\n\
         vc.log([summer.getHours(), summer.getUTCHours(), summer.getTimezoneOffset(), String(summer)]);\n\
         vc.log(String(new Date(Date.UTC(2026, 2, 8, 6, 59, 59))));\n\
         vc.log(String(new Date(Date.UTC(2026, 2, 8, 7))));\n\
         vc.log(String(new Date(Date.UTC(2026, 10, 1, 5, 59, 59))));\n\
         vc.log(String(new Date(Date.UTC(2026, 10, 1, 6))));",
    );
    let expected = json!([
        [12, 17, 300, "Thu Jan 15 2026 12:00:00 GMT-0500"],
        [13, 17, 240, "Wed Jul 15 2026 13:00:00 GMT-0400"],
        "Sun Mar 08 2026 01:59:59 GMT-0500",
        "Sun Mar 08 2026 03:00:00 GMT-0400",
        "Sun Nov 01 2026 01:59:59 GMT-0400",
        "Sun Nov 01 2026 01:00:00 GMT-0500",
    ]);
    assert_eq!(got, expected);
}

#[test]
fn a_date_made_and_changed_in_local_time_keeps_its_clock_time() {
    let mut s = zoned();
    let got = log(
        &mut s,
        "vc.log(new Date(2026, 0, 15, 12).toISOString());\n\
         vc.log(new Date(2026, 6, 15, 12).toISOString());\n\
         var d = new Date(2026, 2, 7, 12);\n\
         d.setDate(8); vc.log([d.getHours(), d.toISOString()]);\n\
         d.setHours(0); vc.log([d.getHours(), d.toISOString()]);\n\
         d.setMonth(6); vc.log([d.getHours(), d.toISOString()]);",
    );
    let expected = json!([
        "2026-01-15T17:00:00.000Z",
        "2026-07-15T16:00:00.000Z",
        [12, "2026-03-08T16:00:00.000Z"],
        [0, "2026-03-08T05:00:00.000Z"],
        [0, "2026-07-08T04:00:00.000Z"],
    ]);
    assert_eq!(got, expected);
}

#[test]
fn an_xmp_date_converts_to_local_time_and_back() {
    let mut s = zoned();
    let got = log(
        &mut s,
        "new ExternalObject('lib:AdobeXMPScript');\n\
         vc.log(new XMPDateTime(new Date(Date.UTC(2026, 6, 15, 17))).toString());\n\
         var d = new XMPDateTime('2026-01-15T17:00:00Z');\n\
         d.convertToLocalTime(); vc.log(d.toString());\n\
         d.convertToUTCTime(); vc.log(d.toString());\n\
         var e = new XMPDateTime('2026-07-15T13:00:00');\n\
         vc.log(e.getDate().toISOString());\n\
         e.setLocalTimeZone(); vc.log(e.toString());",
    );
    let expected = json!([
        "2026-07-15T13:00:00-04:00",
        "2026-01-15T12:00:00-05:00",
        "2026-01-15T17:00:00Z",
        "2026-07-15T17:00:00.000Z",
        "2026-07-15T13:00:00-04:00",
    ]);
    assert_eq!(got, expected);
}

#[test]
fn a_named_engine_uses_the_offset_of_each_run() {
    let mut s = zoned();
    let first = log(&mut s, "#targetengine clock\nvar d = new Date(Date.UTC(2026, 0, 15, 17)); vc.log(d.getHours());");
    assert_eq!(first, json!([12]));
    s.script_local_offset = |_| 2.0 * HOUR;
    assert_eq!(log(&mut s, "#targetengine clock\nvc.log(d.getHours());"), json!([19]));
    s.script_local_offset = |_| f64::NAN;
    assert_eq!(log(&mut s, "#targetengine clock\nvc.log(d.getHours());"), json!([17]), "an offset that is no number is UTC");
}

/// Whatever the computer's zone is, a new session's scripts use it. In the zone UTC this holds
/// without the offset too; the tests above set their own.
#[test]
fn a_new_session_uses_the_computers_time_zone() {
    let (winter, summer) = (1_768_496_400_000.0, 1_784_134_800_000.0);
    let mut s = Session::new();
    let got = log(&mut s, &format!("vc.log(-new Date({winter:.0}).getTimezoneOffset()); vc.log(-new Date({summer:.0}).getTimezoneOffset());"));
    let minutes = |at: usize| got[at].as_f64().unwrap();
    assert_eq!((minutes(0), minutes(1)), (system(winter) / 60_000.0, system(summer) / 60_000.0));
}

/// The calendar repeats every 400 years, so January 15 and July 15 of the year 260000 have the
/// offsets of those days 20,000 years earlier, and so do the ends of the times a `Date` has.
#[test]
fn the_farthest_years_keep_the_offset_of_the_season() {
    const CYCLES: f64 = 50.0 * 146_097.0 * 86_400_000.0;
    for t in [8_142_641_510_400_000.0, 8_142_657_235_200_000.0, 8.64e15, -8.64e15] {
        let offset = system(t);
        let nearer = system(t - CYCLES.copysign(t));
        assert_eq!(offset, nearer, "offset at {t}");
    }
}
