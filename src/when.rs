// SPDX-License-Identifier: MIT OR Apache-2.0
//! Instants in milliseconds since 1970, and the days of a time zone.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

/// Milliseconds since 1970 in UTC.
pub type Millis = i64;

/// Now, by this machine's clock.
pub fn now() -> Millis {
    Timestamp::now().as_millisecond()
}

/// `2027-04-10T09:00:00.000Z`, and no other way to write it.
pub fn parse_instant(text: &str) -> Option<Millis> {
    let shape = matches_shape(text, "2ddd-dd-ddTdd:dd:dd.dddZ");
    let at = shape.then(|| text.parse::<Timestamp>().ok()).flatten()?.as_millisecond();
    (instant(at) == text).then_some(at) // refuses a leap second, which would become another instant
}

/// An instant as the protocol writes it.
pub fn instant(at: Millis) -> String {
    let at = Timestamp::from_millisecond(at).expect("an instant that was read or measured");
    format!("{at:.3}")
}

/// `2027-04-10`, from 1600 to 2999.
pub fn parse_date(text: &str) -> Option<Date> {
    let date: Date = matches_shape(text, "dddd-dd-dd").then(|| text.parse().ok()).flatten()?;
    (1600..3000).contains(&date.year()).then_some(date)
}

/// `d` in the shape stands for a digit, and anything else for itself.
fn matches_shape(text: &str, shape: &str) -> bool {
    text.len() == shape.len()
        && text.bytes().zip(shape.bytes()).all(|(have, want)| if want == b'd' { have.is_ascii_digit() } else { have == want })
}

/// The time zone with exactly this IANA name.
pub fn parse_zone(name: &str) -> Option<TimeZone> {
    let zone = TimeZone::get(name).ok()?;
    (zone.iana_name() == Some(name)).then_some(zone)
}

/// The first instant whose date in the zone is `date` or later. Midnight won't do, because some days have none.
pub fn day_start(date: Date, zone: &TimeZone) -> Millis {
    let midnight = TimeZone::UTC.to_timestamp(date.at(0, 0, 0, 0)).expect("a date from 1600 to 3000").as_second();
    let reached = |second: i64| zone.to_datetime(Timestamp::from_second(second).expect("a date from 1600 to 3000")).date() >= date;
    let (mut before, mut after) = (midnight - 172_800, midnight + 172_800);
    while after - before > 1 {
        let middle = before + (after - before) / 2;
        if reached(middle) {
            after = middle;
        } else {
            before = middle;
        }
    }
    after * 1000
}

/// The day after.
pub fn next_day(date: Date) -> Date {
    date.checked_add(1.day()).expect("a date before 3000")
}
