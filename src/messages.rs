// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a message from an MQTT broker says about a sensor. `protocol/mqtt.md` is the authority.

use serde_json::{Map, Value};
use unicode_normalization::UnicodeNormalization;

use crate::devices;
use crate::measure::Measure;
use crate::store::{Heard, RainCounters, Reading};
use crate::units::Unit;
use crate::when::Millis;

/// The most of a message that is read. Longer ones hold a program's own lists, and no reading.
const MOST_MESSAGE: usize = 64 * 1024;

/// The longest topic, in bytes.
const MOST_TOPIC: usize = 1000;

/// A topic that the owner chose, with or without wildcards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Topic {
    pub number: i64,
    pub filter: String,
    /// The sensor that every message belongs to. Without it, each topic is a sensor.
    pub sensor: Option<String>,
    /// What to read. If it is empty, `KNOWN` says.
    pub reads: Vec<Read>,
}

/// Where a measure stands in a message, and in which unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    pub measure: Measure,
    /// The field in a JSON object. Without it, the message is the number.
    pub field: Option<String>,
    pub unit: Unit,
}

/// The fields that Zigbee2MQTT and rtl_433 use. The first one that a message holds counts.
const KNOWN: [(&str, Measure, Unit); 15] = [
    ("temperature", Measure::AirTemperature, Unit::Celsius),
    ("temperature_C", Measure::AirTemperature, Unit::Celsius),
    ("temperature_F", Measure::AirTemperature, Unit::Fahrenheit),
    ("soil_temperature", Measure::SoilTemperature, Unit::Celsius),
    ("humidity", Measure::Humidity, Unit::Percent),
    ("soil_moisture", Measure::SoilMoisture, Unit::Percent),
    ("moisture", Measure::SoilMoisture, Unit::Percent),
    ("illuminance_lux", Measure::Light, Unit::Lux), // before the next one, which held another scale beside it
    ("illuminance", Measure::Light, Unit::Lux),
    ("light_lux", Measure::Light, Unit::Lux),
    ("rain_mm", Measure::Rain, Unit::Millimeters),
    ("rain_in", Measure::Rain, Unit::Inches),
    ("wind_max_m_s", Measure::WindGust, Unit::MetersPerSecond),
    ("wind_max_km_h", Measure::WindGust, Unit::KilometersPerHour),
    ("wind_max_mi_h", Measure::WindGust, Unit::MilesPerHour),
];

/// Whether a topic that the owner chose covers the topic of a message.
pub fn covers(filter: &str, topic: &str) -> bool {
    if topic.starts_with('$') && !filter.starts_with('$') {
        return false; // the broker's own topics
    }
    let mut levels = topic.split('/');
    for want in filter.split('/') {
        match (want, levels.next()) {
            ("#", _) => return true,
            ("+", Some(_)) => {}
            (want, Some(level)) if want == level => {}
            _ => return false,
        }
    }
    levels.next().is_none()
}

/// Whether a broker would take this as a topic to listen to.
pub fn is_filter(text: &str) -> bool {
    let levels: Vec<&str> = text.split('/').collect();
    let last = levels.len() - 1;
    (1..=MOST_TOPIC).contains(&text.len())
        && !text.chars().any(char::is_control)
        && levels.iter().enumerate().all(|(n, level)| match *level {
            "+" => true,
            "#" => n == last,
            level => !level.contains(['+', '#']),
        })
}

/// What a message says to each of the owner's topics that cover it. A message that the broker kept from before says
/// nothing about now, so it counts only if it holds its own time.
pub fn read(topics: &[Topic], topic: &str, message: &[u8], kept: bool, now: Millis) -> Vec<Heard> {
    if message.len() > MOST_MESSAGE || topic.len() > MOST_TOPIC {
        return Vec::new();
    }
    let text = std::str::from_utf8(message).unwrap_or_default();
    let object = serde_json::from_str::<Map<String, Value>>(text).ok();
    let mut out = Vec::new();
    for Wanted { part, name, reads } in wanted(topics, topic) {
        if reads.is_empty() && object.as_ref().is_some_and(is_report) {
            let timed = |heard: &Heard| !kept || heard.reading.at != now;
            let reports = devices::reports(message, &name, now).unwrap_or_default();
            out.extend(reports.into_iter().filter(timed).map(|heard| {
                let part = if heard.part.is_empty() { part.clone() } else { format!("{part}/{}", heard.part) };
                Heard { part, ..heard }
            }));
        } else if !kept {
            let reads = if reads.is_empty() { object.as_ref().map(known).unwrap_or_default() } else { reads };
            out.extend(values(&reads, text, object.as_ref()).map(|(values, rain)| {
                let battery_low = object.as_ref().and_then(battery_low);
                Heard { part, name, reading: Reading { at: now, values }, rain, battery_low }
            }));
        }
    }
    out
}

/// One sensor to look for in a message.
struct Wanted {
    part: String,
    name: String,
    /// If it is empty, `KNOWN` says.
    reads: Vec<Read>,
}

/// The sensors that the owner's topics name for a message, each of them once, so that rain counts once.
fn wanted(topics: &[Topic], topic: &str) -> Vec<Wanted> {
    let covering = || topics.iter().filter(|chosen| covers(&chosen.filter, topic));
    let told = covering().any(|chosen| !chosen.reads.is_empty()); // then there is nothing to guess
    let mut out: Vec<Wanted> = Vec::new();
    for chosen in covering().filter(|chosen| !told || !chosen.reads.is_empty()) {
        let (part, name) = match &chosen.sensor {
            Some(name) => (format!("named/{name}"), name.clone()),
            None => (format!("topic/{topic}"), name(&chosen.filter, topic)),
        };
        match out.iter_mut().find(|wanted| wanted.part == part) {
            Some(wanted) => {
                for read in &chosen.reads {
                    if !wanted.reads.iter().any(|before| before.measure == read.measure) {
                        wanted.reads.push(read.clone());
                    }
                }
            }
            None => out.push(Wanted { part, name, reads: chosen.reads.clone() }),
        }
    }
    out
}

/// Whether an object is a report as `protocol/devices.md` describes it.
fn is_report(object: &Map<String, Value>) -> bool {
    Measure::ALL.into_iter().any(|measure| object.contains_key(measure.field()))
}

/// What to read from an object whose owner didn't say.
fn known(object: &Map<String, Value>) -> Vec<Read> {
    // A probe that measures the moisture of the soil and not of the air is in the ground, and so is its thermometer.
    let has = |wanted| KNOWN.iter().any(|&(field, measure, _)| measure == wanted && object.contains_key(field));
    let in_soil = has(Measure::SoilMoisture) && !has(Measure::Humidity) && !has(Measure::SoilTemperature);
    let mut out: Vec<Read> = Vec::new();
    for (field, measure, unit) in KNOWN {
        let measure = if in_soil && measure == Measure::AirTemperature { Measure::SoilTemperature } else { measure };
        if object.contains_key(field) && !out.iter().any(|read| read.measure == measure) {
            out.push(Read { measure, field: Some(field.to_owned()), unit });
        }
    }
    out
}

type Values = (Vec<(Measure, i64)>, Option<RainCounters>);

/// What a message holds of what the owner wants, or `None` if it holds nothing.
fn values(reads: &[Read], text: &str, object: Option<&Map<String, Value>>) -> Option<Values> {
    let mut values = Vec::new();
    let mut rain = None;
    for read in reads {
        let number = match &read.field {
            None => read.unit.read(text),
            Some(field) => match object.and_then(|object| find(object, field)) {
                Some(Value::Number(number)) => read.unit.read(&number.to_string()),
                Some(Value::String(text)) => read.unit.read(text),
                _ => None,
            },
        };
        match number {
            // One total stands for both counters. It starts over when the gauge does.
            Some(total) if read.measure == Measure::Rain => rain = Some(RainCounters { day_um: total, year_um: Some(total) }),
            Some(value) => values.push((read.measure, value)),
            None => {}
        }
    }
    values.sort();
    (!values.is_empty() || rain.is_some()).then_some((values, rain))
}

/// The value of a field, or of one inside another, such as `AM2301.Temperature`.
fn find<'a>(object: &'a Map<String, Value>, field: &str) -> Option<&'a Value> {
    object.get(field).or_else(|| {
        let (outer, inner) = field.split_once('.')?;
        find(object.get(outer)?.as_object()?, inner)
    })
}

/// Only what says yes or no. Which percentage or voltage is low depends on the device.
fn battery_low(object: &Map<String, Value>) -> Option<bool> {
    match (object.get("battery_low"), object.get("battery_ok")) {
        (Some(Value::Bool(low)), _) => Some(*low),
        (_, Some(Value::Number(ok))) => Some(ok.as_f64()? == 0.0),
        _ => None,
    }
}

/// What to call a topic's sensor: the part that a wildcard stood for, or all of it.
fn name(filter: &str, topic: &str) -> String {
    let fixed = filter.find(['+', '#']).unwrap_or(0);
    let rest = topic.get(fixed..).filter(|rest| !rest.is_empty()).unwrap_or(topic);
    let name: String = rest.nfc().filter(|c| !c.is_control()).take(100).collect();
    if name.is_empty() { "MQTT".into() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        for (filter, topic, expect) in [
            ("a/b", "a/b", true),
            ("a/b", "a/b/c", false),
            ("a/b", "a", false),
            ("a/+", "a/b", true),
            ("a/+", "a", false),
            ("a/+", "a/b/c", false),
            ("a/+/c", "a/b/c", true),
            ("a/#", "a/b/c", true),
            ("a/#", "a", true),
            ("#", "a", true),
            ("#", "$SYS/uptime", false),
            ("$SYS/#", "$SYS/uptime", true),
        ] {
            assert_eq!(covers(filter, topic), expect, "{filter} {topic}");
        }
        for (filter, expect) in [("a/b c/+/#", true), ("+", true), ("", false), ("a/#/b", false), ("a/b+", false), ("a\n", false)] {
            assert_eq!(is_filter(filter), expect, "{filter}");
        }
    }

    #[test]
    fn a_topic_gives_a_name() {
        assert_eq!(name("zigbee2mqtt/#", "zigbee2mqtt/greenhouse/bed 1"), "greenhouse/bed 1");
        assert_eq!(name("a/b", "a/b"), "a/b");
        assert_eq!(name("a/#", "a"), "a");
        assert_eq!(name("+", "e\u{301}"), "é");
        assert_eq!(name("+", &"x".repeat(200)).len(), 100);
    }
}
