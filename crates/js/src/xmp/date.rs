//! The date-time values of XMP, as the XMP Specification Part 1 (ISO 16684-1, 8.2.1.2,
//! <https://raw.githubusercontent.com/adobe/XMP-Toolkit-SDK/main/docs/XMPSpecificationPart1.pdf>)
//! writes them: `YYYY`, `YYYY-MM`, `YYYY-MM-DD`, or a day followed by `Thh:mm`, `Thh:mm:ss` or
//! `Thh:mm:ss.s` and an optional zone, `Z`, `+hh:mm` or `-hh:mm`.
//!
//! A [`DateTime`] keeps which parts it has, so a value is written with the parts it was read with;
//! a time is always written with its seconds. VectorCraft's own rules: a text holds at most
//! [`MAX_TEXT`] characters; digits of a fraction past the ninth are left out, as a value has
//! nanoseconds; and a day the month does not have is no date.

use crate::date_builtins::{civil, is_date, make_day};

/// The most characters of a date-time's text.
pub(crate) const MAX_TEXT: usize = 64;

const MINUTES_PER_HOUR: i64 = 60;
const MINUTES_PER_DAY: i64 = 24 * MINUTES_PER_HOUR;

/// Why a date-time has no text or no instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DateError {
    /// The month has no such day.
    Day,
    /// The offset from UTC has no direction.
    Sign,
    /// The year is not one from 0 to 9999.
    Year,
}

/// A date with the parts it has. A value with a time has a month and a day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DateTime {
    year: i32,
    /// 0 for a year alone.
    month: i32,
    /// 0 for a year or a month alone.
    day: i32,
    time: Option<Time>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Time {
    hour: i32,
    minute: i32,
    second: i32,
    nanosecond: i32,
    /// `None` when the zone is not known.
    zone: Option<Zone>,
}

/// An offset from UTC: `sign` is 1 east of it, -1 west of it and 0 for UTC itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Zone {
    sign: i32,
    hour: i32,
    minute: i32,
}

/// The fields a script reads and sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Nanosecond,
    TzSign,
    TzHour,
    TzMinute,
}

impl Field {
    /// The least and the greatest value of the field.
    pub(crate) fn range(self) -> (i32, i32) {
        match self {
            Field::Year => (0, 9999),
            Field::Month => (1, 12),
            Field::Day => (1, 31),
            Field::Hour | Field::TzHour => (0, 23),
            Field::Minute | Field::Second | Field::TzMinute => (0, 59),
            Field::Nanosecond => (0, 999_999_999),
            Field::TzSign => (-1, 1),
        }
    }
}

impl Zone {
    pub(crate) const UTC: Zone = Zone { sign: 0, hour: 0, minute: 0 };

    /// The zone `offset` milliseconds east of UTC, to the nearest minute less than a day away.
    pub(crate) fn from_offset(offset: f64) -> Zone {
        let minutes = ((offset / 60_000.0).round() as i64).clamp(1 - MINUTES_PER_DAY, MINUTES_PER_DAY - 1);
        let part = |n: i64| i32::try_from(n).unwrap_or(0);
        Zone { sign: part(minutes.signum()), hour: part(minutes.abs() / MINUTES_PER_HOUR), minute: part(minutes.abs() % MINUTES_PER_HOUR) }
    }

    /// The minutes the zone is east of UTC.
    pub(crate) fn minutes(self) -> i64 {
        i64::from(self.sign) * (i64::from(self.hour) * MINUTES_PER_HOUR + i64::from(self.minute))
    }
}

/// The part of a text not read yet.
struct Rest<'a>(&'a [u8]);

impl Rest<'_> {
    /// Reads the byte `b` when it is next.
    fn eat(&mut self, b: u8) -> Option<()> {
        self.0 = self.0.strip_prefix(&[b])?;
        Some(())
    }

    /// Reads a number of `digits` digits from `least` to `most`.
    fn number(&mut self, digits: usize, least: i32, most: i32) -> Option<i32> {
        let (head, rest) = self.0.split_at_checked(digits)?;
        let mut n = 0;
        for b in head {
            if !b.is_ascii_digit() {
                return None;
            }
            n = n * 10 + i32::from(b - b'0');
        }
        self.0 = rest;
        (least..=most).contains(&n).then_some(n)
    }

    /// Reads one digit or more of a fraction of a second, as nanoseconds.
    fn fraction(&mut self) -> Option<i32> {
        let digits = self.0.iter().take_while(|b| b.is_ascii_digit()).count();
        let (head, rest) = self.0.split_at_checked(digits).filter(|(head, _)| !head.is_empty())?;
        self.0 = rest;
        Some((0..9).fold(0, |n, at| n * 10 + head.get(at).map_or(0, |b| i32::from(b - b'0'))))
    }

    fn time(&mut self) -> Option<Time> {
        let hour = self.number(2, 0, 23)?;
        self.eat(b':')?;
        let mut time = Time { hour, minute: self.number(2, 0, 59)?, ..Time::default() };
        if self.eat(b':').is_some() {
            time.second = self.number(2, 0, 59)?;
            if self.eat(b'.').is_some() {
                time.nanosecond = self.fraction()?;
            }
        }
        time.zone = match self.0 {
            [] => return Some(time),
            [b'Z'] => return Some(Time { zone: Some(Zone::UTC), ..time }),
            [b'+', ..] => Some(Zone { sign: 1, ..Zone::UTC }),
            [b'-', ..] => Some(Zone { sign: -1, ..Zone::UTC }),
            _ => return None,
        };
        self.0 = self.0.get(1..)?;
        if let Some(zone) = &mut time.zone {
            zone.hour = self.number(2, 0, 23)?;
            self.eat(b':')?;
            zone.minute = self.number(2, 0, 59)?;
        }
        self.0.is_empty().then_some(time)
    }
}

impl DateTime {
    /// The date-time `s` writes, `None` for any other text.
    pub(crate) fn parse(s: &str) -> Option<DateTime> {
        let mut rest = Rest(s.as_bytes());
        let mut date = DateTime { year: rest.number(4, 0, 9999)?, ..DateTime::default() };
        if rest.0.is_empty() {
            return Some(date);
        }
        rest.eat(b'-')?;
        date.month = rest.number(2, 1, 12)?;
        if rest.0.is_empty() {
            return Some(date);
        }
        rest.eat(b'-')?;
        date.day = rest.number(2, 1, 31)?;
        if !rest.0.is_empty() {
            rest.eat(b'T')?;
            date.time = Some(rest.time()?);
        }
        date.check().is_ok().then_some(date)
    }

    /// The date-time `minutes` after 1970-01-01T00:00 in `zone`'s own time.
    pub(crate) fn at(minutes: i64, second: i32, nanosecond: i32, zone: Zone) -> Result<DateTime, DateError> {
        let (year, month, day) = civil(minutes.div_euclid(MINUTES_PER_DAY) as f64).ok_or(DateError::Year)?;
        if !(0.0..=9999.0).contains(&year) {
            return Err(DateError::Year);
        }
        let of_day = minutes.rem_euclid(MINUTES_PER_DAY);
        let part = |n: i64| i32::try_from(n).unwrap_or(0);
        Ok(DateTime {
            year: year as i32,
            month: month as i32 + 1,
            day: day as i32,
            time: Some(Time { hour: part(of_day / MINUTES_PER_HOUR), minute: part(of_day % MINUTES_PER_HOUR), second, nanosecond, zone: Some(zone) }),
        })
    }

    /// Refuses a value with no text: fields are set one at a time, so a month can be left with a day
    /// it does not have, and an offset without a direction.
    pub(crate) fn check(&self) -> Result<(), DateError> {
        if self.day > 0 && !is_date(f64::from(self.year), f64::from(self.month), f64::from(self.day)) {
            return Err(DateError::Day);
        }
        match self.zone() {
            Some(Zone { sign: 0, hour, minute }) if hour != 0 || minute != 0 => Err(DateError::Sign),
            _ => Ok(()),
        }
    }

    pub(crate) fn text(&self) -> Result<String, DateError> {
        self.check()?;
        let mut s = format!("{:04}", self.year);
        for part in [self.month, self.day] {
            if part > 0 {
                s.push_str(&format!("-{part:02}"));
            }
        }
        if let Some(t) = self.time {
            s.push_str(&format!("T{:02}:{:02}:{:02}", t.hour, t.minute, t.second));
            if t.nanosecond > 0 {
                s.push_str(format!(".{:09}", t.nanosecond).trim_end_matches('0'));
            }
            match t.zone {
                Some(Zone { sign: 0, .. }) => s.push('Z'),
                Some(z) => s.push_str(&format!("{}{:02}:{:02}", if z.sign < 0 { '-' } else { '+' }, z.hour, z.minute)),
                None => {}
            }
        }
        Ok(s)
    }

    /// The zone, `None` when it is not known.
    pub(crate) fn zone(&self) -> Option<Zone> {
        self.time.and_then(|t| t.zone)
    }

    /// The minutes from 1970-01-01T00:00 to the value, both in the value's own time. A missing month
    /// or day is the first, and a missing time is midnight.
    pub(crate) fn wall_minutes(&self) -> i64 {
        let day = make_day(f64::from(self.year), f64::from(self.month.max(1) - 1), f64::from(self.day.max(1)));
        let time = self.time.unwrap_or_default();
        day as i64 * MINUTES_PER_DAY + i64::from(time.hour) * MINUTES_PER_HOUR + i64::from(time.minute)
    }

    pub(crate) fn second(&self) -> i32 {
        self.time.map_or(0, |t| t.second)
    }

    pub(crate) fn nanosecond(&self) -> i32 {
        self.time.map_or(0, |t| t.nanosecond)
    }

    /// The whole milliseconds since the minute of the value began.
    pub(crate) fn milliseconds(&self) -> i32 {
        self.second() * 1000 + self.nanosecond() / 1_000_000
    }

    /// The value of `field`, 0 for a part the value does not have.
    pub(crate) fn get(&self, field: Field) -> i32 {
        let time = self.time.unwrap_or_default();
        let zone = time.zone.unwrap_or_default();
        match field {
            Field::Year => self.year,
            Field::Month => self.month,
            Field::Day => self.day,
            Field::Hour => time.hour,
            Field::Minute => time.minute,
            Field::Second => time.second,
            Field::Nanosecond => time.nanosecond,
            Field::TzSign => zone.sign,
            Field::TzHour => zone.hour,
            Field::TzMinute => zone.minute,
        }
    }

    /// Sets `field` to `n`, which is in its range. The larger parts the text needs are added: a day
    /// needs a month, a time needs a day, and a zone needs a time. A `tzSign` of 0 is UTC, so it
    /// clears the offset.
    pub(crate) fn set(&mut self, field: Field, n: i32) {
        match field {
            Field::Year => self.year = n,
            Field::Month => self.month = n,
            Field::Day => {
                self.month = self.month.max(1);
                self.day = n;
            }
            Field::Hour => self.time_mut().hour = n,
            Field::Minute => self.time_mut().minute = n,
            Field::Second => self.time_mut().second = n,
            Field::Nanosecond => self.time_mut().nanosecond = n,
            Field::TzSign if n == 0 => self.set_zone(Zone::UTC),
            Field::TzSign => self.zone_mut().sign = n,
            Field::TzHour => self.zone_mut().hour = n,
            Field::TzMinute => self.zone_mut().minute = n,
        }
    }

    pub(crate) fn set_zone(&mut self, zone: Zone) {
        self.time_mut().zone = Some(zone);
    }

    fn time_mut(&mut self) -> &mut Time {
        self.month = self.month.max(1);
        self.day = self.day.max(1);
        self.time.get_or_insert_default()
    }

    fn zone_mut(&mut self) -> &mut Zone {
        self.time_mut().zone.get_or_insert_default()
    }
}
