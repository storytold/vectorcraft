//! The time zone a script's `Date` and `XMPDateTime` use for local time.

/// Local time's offset from UTC, in milliseconds, at a time value (milliseconds since 1970-01-01
/// UTC).
pub type LocalOffset = fn(f64) -> f64;

/// The browser lookup clamps to the time value limits of `Date`.
#[cfg(target_arch = "wasm32")]
const FARTHEST: f64 = 8.64e15;
/// The native lookup shifts time values more than about 253,000 years from 1970 by 50
/// Gregorian cycles toward 1970 to stay within the years `chrono` supports.
#[cfg(not(target_arch = "wasm32"))]
const FARTHEST: f64 = 8.0e15;

/// A 400-year Gregorian cycle in milliseconds. Its whole number of weeks preserves weekdays.
#[cfg(not(target_arch = "wasm32"))]
const CYCLE: f64 = 146_097.0 * 86_400_000.0;

/// Checks noon on two days per month because a clock change can skip one of them.
/// If the check fails, the next call asks the zone again.
#[cfg(not(target_arch = "wasm32"))]
fn zone_is_readable() -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};

    use chrono::{Local, TimeZone};

    static READABLE: AtomicBool = AtomicBool::new(false);
    if READABLE.load(Ordering::Relaxed) {
        return true;
    }

    let answers = |month, day| Local.with_ymd_and_hms(2026, month, day, 12, 0, 0).earliest().is_some();
    let readable = (1..=12).all(|month| answers(month, 10) || answers(month, 20));
    if readable {
        READABLE.store(true, Ordering::Relaxed);
    }
    readable
}

/// The offset of the computer's time zone, or 0 when it cannot be read.
#[cfg(not(target_arch = "wasm32"))]
pub fn system(utc: f64) -> f64 {
    use chrono::{Local, TimeZone};

    let utc = if utc.is_finite() && utc.abs() > FARTHEST { utc - (50.0 * CYCLE).copysign(utc) } else { utc };
    let Some(at) = chrono::DateTime::from_timestamp_millis(utc as i64) else { return 0.0 };
    // Catch panics from either time zone operation.
    let Ok(seconds) = std::panic::catch_unwind(|| {
        // Check that the zone is readable before looking up the offset.
        if !zone_is_readable() {
            return 0;
        }
        Local.offset_from_utc_datetime(&at.naive_utc()).local_minus_utc()
    }) else {
        return 0.0;
    };
    f64::from(seconds) * 1000.0
}

/// The offset of the browser's time zone, including seconds, or 0 for an invalid date.
#[cfg(target_arch = "wasm32")]
pub fn system(utc: f64) -> f64 {
    const DAY: f64 = 86_400_000.0;

    let at = js_sys::Date::new_0();
    at.set_time(utc.clamp(-FARTHEST, FARTHEST));
    let about = -at.get_timezone_offset() * 60_000.0;
    if !about.is_finite() {
        return 0.0;
    }

    let local = f64::from(at.get_hours()) * 3_600_000.0 + f64::from(at.get_minutes()) * 60_000.0 + f64::from(at.get_seconds()) * 1000.0;
    let utc = f64::from(at.get_utc_hours()) * 3_600_000.0 + f64::from(at.get_utc_minutes()) * 60_000.0 + f64::from(at.get_utc_seconds()) * 1000.0;
    let shown = local - utc;
    shown + ((about - shown) / DAY).round() * DAY
}
