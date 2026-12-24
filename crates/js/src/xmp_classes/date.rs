//! `XMPDateTime` and the date values `XMPMeta` reads and writes with `XMPConst.XMPDATE`, each of
//! which holds a [`DateTime`].
//!
//! Local time is that of the script's `Date`. VectorCraft's own rules: a value without a time zone is
//! local time where an instant is needed, except between two such values; setting a field adds the
//! larger parts its text needs; a value that is no date throws when its text or its instant is
//! asked for; and a number of the wrong type or with a fraction throws, while one outside the range
//! of its field is set to the nearest end, as the reference says.

use super::{accessor, arg, ids, method, not_simple, shown, slot, spend, string, text, wrong_object};
use crate::heap::{Class, OBJECT_BYTES, ObjId, Object, Prop, key};
use crate::interp::{Abrupt, ErrorType, Interp, JsResult};
use crate::value::{Str, Value};
use crate::xmp::date::{DateError, DateTime, Field, MAX_TEXT, Zone};

/// The value of `XMPConst.XMPDATE`, which the reference's example for changing metadata passes as
/// text.
pub(super) const VALUE_TYPE: &str = "xmpdate";

/// The bytes of a [`DateTime`], which its object holds beside itself.
const DATE_BYTES: usize = std::mem::size_of::<DateTime>();

const MS_PER_MINUTE: f64 = 60_000.0;

/// Is `v` the value type `XMPConst.XMPDATE`?
pub(super) fn is_value_type(v: &Value) -> bool {
    matches!(v, Value::String(s) if s.len() == VALUE_TYPE.len() && s.to_rust_string() == VALUE_TYPE)
}

fn date_error(i: &mut Interp, what: &str, e: DateError) -> Abrupt {
    let why = match e {
        DateError::Day => "the month has no such day",
        DateError::Sign => "the time zone offset has a tzSign of 0",
        DateError::Year => "the year is not from 0 to 9999",
    };
    i.throw(ErrorType::Range, &format!("{what}: {why}"))
}

/// The date-time the text `s` writes.
fn parse(i: &mut Interp, s: &Str, what: &str) -> JsResult<DateTime> {
    if s.len() > MAX_TEXT {
        return Err(i.throw(ErrorType::Range, &format!("{what}: the text of a date holds at most {MAX_TEXT} characters")));
    }
    spend(i, s.len())?;
    let s = s.to_rust_string();
    DateTime::parse(&s).ok_or_else(|| {
        let s = shown(&s);
        i.throw(ErrorType::Range, &format!("{what}: {s} is not a date in the ISO 8601 form XMP uses"))
    })
}

/// The date-time of the time value `t` of a `Date`, in local time.
fn from_time(i: &mut Interp, t: f64, what: &str) -> JsResult<DateTime> {
    if t.is_nan() {
        return Err(i.throw(ErrorType::Range, &format!("{what}: the Date is not valid")));
    }
    let zone = Zone::from_offset(i.local_offset(t));
    let minutes = (t / MS_PER_MINUTE).floor();
    let ms = (t - minutes * MS_PER_MINUTE) as i32;
    DateTime::at(minutes as i64 + zone.minutes(), ms / 1000, ms % 1000 * 1_000_000, zone).map_err(|e| date_error(i, what, e))
}

/// The value a member stores for the date argument `v`: an `XMPDateTime`, a `Date` or a date's text.
fn date_arg(i: &mut Interp, v: &Value, what: &str) -> JsResult<DateTime> {
    if let Value::String(s) = v {
        return parse(i, s, what);
    }
    match v.as_object().and_then(|o| i.heap.object(o)).map(|o| &o.class) {
        Some(Class::XmpDate(d)) => Ok(**d),
        Some(Class::Date(t)) => {
            let t = *t;
            from_time(i, t, what)
        }
        _ => Err(i.type_error(&format!("{what}: the value is not an XMPDateTime, a Date or a string"))),
    }
}

/// The text `setProperty` stores for `v` with the value type `XMPDATE`.
pub(super) fn value_text(i: &mut Interp, v: &Value, what: &str) -> JsResult<String> {
    let date = date_arg(i, v, what)?;
    date.text().map_err(|e| date_error(i, what, e))
}

fn new_date(i: &mut Interp, date: DateTime) -> JsResult<Value> {
    let proto = ids(i)?.date_proto;
    i.reserve_heap(OBJECT_BYTES + DATE_BYTES)?;
    let o = i.heap.alloc_object(Object::new(Class::XmpDate(Box::new(date)), Some(proto)));
    i.heap.bytes = i.heap.bytes.saturating_add(DATE_BYTES);
    Ok(Value::Object(o))
}

/// Gives the `XMPProperty` `property` an `XMPDateTime` for its text. `undefined`, for a property that
/// is not there, stays.
pub(super) fn with_date(i: &mut Interp, property: Value, what: &str) -> JsResult<Value> {
    let Some(o) = property.as_object() else { return Ok(property) };
    i.rooted(std::slice::from_ref(&property), |i| {
        let Value::String(s) = slot(i, o, "value")? else {
            let path = slot(i, o, "path")?;
            let path = text(i, &path)?;
            return Err(not_simple(i, what, &path));
        };
        let date = parse(i, &s, what)?;
        let value = new_date(i, date)?;
        let Some(Prop::Data { flags, .. }) = i.get_own_property(o, &key("value"))? else {
            return Err(Abrupt::Internal("an XMPProperty lost its value".into()));
        };
        i.define(o, key("value"), Prop::Data { value, flags })
    })?;
    Ok(property)
}

// ---- XMPDateTime ----

/// `new XMPDateTime()`, `new XMPDateTime(date)` and `new XMPDateTime(iso8601Date)`. VectorCraft's own
/// rule: another `XMPDateTime` is copied.
pub(super) fn ctor(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let date = match arg(args, 0) {
        Value::Undefined => DateTime::default(),
        v => date_arg(i, &v, "XMPDateTime")?,
    };
    new_date(i, date)
}

fn date_of(i: &mut Interp, v: &Value, what: &str) -> JsResult<(ObjId, DateTime)> {
    let found = v.as_object().and_then(|o| match i.heap.object(o).map(|ob| &ob.class) {
        Some(Class::XmpDate(d)) => Some((o, **d)),
        _ => None,
    });
    found.ok_or_else(|| wrong_object(i, what, "XMPDateTime"))
}

/// [`date_of`] for a member that needs a value that is a date.
fn real_date(i: &mut Interp, v: &Value, what: &str) -> JsResult<(ObjId, DateTime)> {
    let (o, date) = date_of(i, v, what)?;
    date.check().map_err(|e| date_error(i, what, e))?;
    Ok((o, date))
}

fn store(i: &mut Interp, o: ObjId, date: DateTime) -> JsResult<Value> {
    match i.heap.object_mut(o).map(|ob| &mut ob.class) {
        Some(Class::XmpDate(d)) => **d = date,
        _ => return Err(Abrupt::Internal("an XMPDateTime lost its date".into())),
    }
    Ok(Value::Undefined)
}

/// The milliseconds from 1970-01-01T00:00 to `date`, whose minutes from then are `minutes`.
fn time_value(minutes: i64, date: &DateTime) -> f64 {
    minutes as f64 * MS_PER_MINUTE + f64::from(date.milliseconds())
}

/// The zone of local time when its clocks show the fields of `date`.
fn zone_at_local(i: &Interp, date: &DateTime) -> Zone {
    let local = time_value(date.wall_minutes(), date);
    Zone::from_offset(local - i.utc(local))
}

/// The minutes from 1970-01-01T00:00 UTC to `date`, which is in local time when its zone is not known.
fn utc_minutes(i: &Interp, date: &DateTime) -> i64 {
    date.wall_minutes() - date.zone().unwrap_or_else(|| zone_at_local(i, date)).minutes()
}

fn compare_to(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPDateTime.compareTo";
    let (_, a) = real_date(i, &this, what)?;
    let (_, b) = real_date(i, &arg(args, 0), what)?;
    let both_local = a.zone().is_none() && b.zone().is_none();
    let minutes = |d: &DateTime| if both_local { d.wall_minutes() } else { utc_minutes(i, d) };
    let order = minutes(&a).cmp(&minutes(&b)).then(a.second().cmp(&b.second())).then(a.nanosecond().cmp(&b.nanosecond()));
    Ok(Value::Number(f64::from(order as i8)))
}

/// Changes the zone of the `XMPDateTime` `this` to `zone`, given the time value of its instant, and
/// its fields to the same instant there.
fn convert(i: &mut Interp, this: &Value, what: &str, zone: impl FnOnce(&Interp, f64) -> Zone) -> JsResult<Value> {
    let (o, date) = real_date(i, this, what)?;
    let utc = utc_minutes(i, &date);
    let zone = zone(i, time_value(utc, &date));
    let converted = DateTime::at(utc + zone.minutes(), date.second(), date.nanosecond(), zone).map_err(|e| date_error(i, what, e))?;
    store(i, o, converted)
}

fn convert_to_local_time(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    convert(i, &this, "XMPDateTime.convertToLocalTime", |i, utc| Zone::from_offset(i.local_offset(utc)))
}

fn convert_to_utc_time(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    convert(i, &this, "XMPDateTime.convertToUTCTime", |_, _| Zone::UTC)
}

fn set_local_time_zone(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPDateTime.setLocalTimeZone";
    let (o, mut date) = date_of(i, &this, what)?;
    // The zone being replaced can be an offset without a direction.
    date.set_zone(Zone::UTC);
    date.check().map_err(|e| date_error(i, what, e))?;
    date.set_zone(zone_at_local(i, &date));
    store(i, o, date)
}

fn get_date(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let (_, date) = real_date(i, &this, "XMPDateTime.getDate")?;
    let t = time_value(utc_minutes(i, &date), &date);
    crate::file_classes::date(i, Value::Number(t))
}

fn to_string(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPDateTime.toString";
    let (_, date) = date_of(i, &this, what)?;
    let s = date.text().map_err(|e| date_error(i, what, e))?;
    string(i, &s)
}

/// The fields and their names, in the reference's order.
const FIELDS: [(&str, Field); 10] = [
    ("year", Field::Year),
    ("month", Field::Month),
    ("day", Field::Day),
    ("hour", Field::Hour),
    ("minute", Field::Minute),
    ("second", Field::Second),
    ("nanosecond", Field::Nanosecond),
    ("tzSign", Field::TzSign),
    ("tzHour", Field::TzHour),
    ("tzMinute", Field::TzMinute),
];

fn get_field<const AT: usize>(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let (name, field) = FIELDS[AT];
    let (_, date) = date_of(i, &this, &format!("XMPDateTime.{name}"))?;
    Ok(Value::Number(f64::from(date.get(field))))
}

fn set_field<const AT: usize>(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let (name, field) = FIELDS[AT];
    let what = format!("XMPDateTime.{name}");
    let (o, mut date) = date_of(i, &this, &what)?;
    let n = match arg(args, 0) {
        Value::Number(n) if !n.is_nan() => n,
        _ => return Err(i.type_error(&format!("{what}: the value is not a number"))),
    };
    if n.is_finite() && n.fract() != 0.0 {
        return Err(i.throw(ErrorType::Range, &format!("{what}: the value is not a whole number")));
    }
    let (least, most) = field.range();
    date.set(field, n.clamp(f64::from(least), f64::from(most)) as i32);
    store(i, o, date)
}

pub(super) fn members(i: &mut Interp, proto: ObjId) -> JsResult<()> {
    method(i, proto, "compareTo", compare_to, 1)?;
    method(i, proto, "convertToLocalTime", convert_to_local_time, 0)?;
    method(i, proto, "convertToUTCTime", convert_to_utc_time, 0)?;
    method(i, proto, "getDate", get_date, 0)?;
    method(i, proto, "setLocalTimeZone", set_local_time_zone, 0)?;
    method(i, proto, "toString", to_string, 0)?;
    accessor(i, proto, FIELDS[0].0, get_field::<0>, set_field::<0>)?;
    accessor(i, proto, FIELDS[1].0, get_field::<1>, set_field::<1>)?;
    accessor(i, proto, FIELDS[2].0, get_field::<2>, set_field::<2>)?;
    accessor(i, proto, FIELDS[3].0, get_field::<3>, set_field::<3>)?;
    accessor(i, proto, FIELDS[4].0, get_field::<4>, set_field::<4>)?;
    accessor(i, proto, FIELDS[5].0, get_field::<5>, set_field::<5>)?;
    accessor(i, proto, FIELDS[6].0, get_field::<6>, set_field::<6>)?;
    accessor(i, proto, FIELDS[7].0, get_field::<7>, set_field::<7>)?;
    accessor(i, proto, FIELDS[8].0, get_field::<8>, set_field::<8>)?;
    accessor(i, proto, FIELDS[9].0, get_field::<9>, set_field::<9>)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LimitKind, Limits, Options};

    fn interp() -> Interp {
        let mut i = Interp::new(Options::default(), Limits::default());
        crate::xmp_classes::install(&mut i).unwrap();
        i
    }

    #[test]
    fn a_date_is_charged_its_object_and_its_value() {
        let mut i = interp();
        i.collect_garbage();
        let before = i.settled_heap_bytes();
        let charged = before + OBJECT_BYTES + std::mem::size_of::<DateTime>();
        let date = new_date(&mut i, DateTime::default()).unwrap();
        assert_eq!(i.settled_heap_bytes(), charged);
        i.rooted(&[date], |i| {
            i.collect_garbage();
            assert_eq!(i.settled_heap_bytes(), charged, "after a collection");
            Ok(())
        })
        .unwrap();
        i.collect_garbage();
        assert_eq!(i.settled_heap_bytes(), before);

        i.limits.heap_bytes = charged - 1;
        let result = new_date(&mut i, DateTime::default());
        assert!(matches!(result, Err(Abrupt::Limit(LimitKind::Heap))), "{result:?}");
        i.limits.heap_bytes = charged;
        new_date(&mut i, DateTime::default()).unwrap();
    }

    #[test]
    fn reading_the_text_of_a_date_takes_fuel() {
        let mut i = interp();
        let text = [Value::str("2020-01-01")];
        i.fuel = 1;
        ctor(&mut i, Value::Undefined, &text, true).unwrap();
        assert_eq!(i.fuel, 0);
        ctor(&mut i, Value::Undefined, &[], true).unwrap();
        let result = ctor(&mut i, Value::Undefined, &text, true);
        assert!(matches!(result, Err(Abrupt::Limit(LimitKind::Fuel))), "{result:?}");
    }
}
