// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an Ecowitt gateway or weather station sends when its owner sets up a customized server with Ecowitt's protocol.
//!
//! It is a form, such as `tempf=70.3&humidity=32&soilmoisture1=41`, in American units whatever its app shows.

use std::collections::HashMap;

use crate::measure::Measure;
use crate::store::{Heard, RainCounters, Reading};
use crate::units::Unit;
use crate::when::Millis;

/// Each measure with the field that holds it.
type Fields = &'static [(Measure, &'static str)];

/// The gateway's own sensors, and those that stand outdoors.
const PLACES: [(&str, &str, Fields, &[&str]); 2] = [
    ("indoors", "Indoors", &[(Measure::AirTemperature, "tempinf"), (Measure::Humidity, "humidityin")], &["wh25batt"]),
    (
        "outdoors",
        "Outdoors",
        &[
            (Measure::AirTemperature, "tempf"),
            (Measure::Humidity, "humidity"),
            (Measure::Light, "solarradiation"),
            (Measure::WindGust, "windgustmph"),
        ],
        &["wh65batt", "wh26batt"],
    ),
];

/// Sensors that come in numbered channels. `#` stands for the number.
const CHANNELS: [(&str, &str, u32, Fields, &str); 4] = [
    ("air", "Thermometer", 8, &[(Measure::AirTemperature, "temp#f"), (Measure::Humidity, "humidity#")], "batt#"),
    ("soil", "Soil Moisture", 16, &[(Measure::SoilMoisture, "soilmoisture#")], ""),
    ("probe", "Probe", 8, &[(Measure::SoilTemperature, "tf_ch#")], ""),
    ("soil-ec", "Soil Probe", 16, &[(Measure::SoilTemperature, "soil_ec_temp#"), (Measure::SoilMoisture, "soil_ec_hum#")], ""),
];

/// Rain gauges: one with a tipping bucket, and one that listens to the drops.
const GAUGES: [(&str, &str, &str, &str); 2] = [
    ("rain", "Rain Gauge", "dailyrainin", "yearlyrainin"),
    ("rain-piezo", "Rain Gauge Without Moving Parts", "drain_piezo", "yrain_piezo"),
];

/// What the form says, or `None` if it isn't one. The time is ours, because some models send the word `now`.
pub fn read(body: &[u8], now: Millis) -> Option<Vec<Heard>> {
    let form: HashMap<String, String> = form_urlencoded::parse(body).into_owned().collect();
    if !form.contains_key("PASSKEY") || !form.contains_key("stationtype") {
        return None;
    }
    let mut out = Vec::new();
    let mut add = |part: String, name: String, fields: &[(Measure, String)], rain: Option<RainCounters>, batteries: &[String]| {
        let values = fields.iter().filter_map(|(measure, field)| Some((*measure, value(*measure, form.get(field)?)?)));
        let reading = Reading { at: now, values: values.collect() };
        let low: Vec<bool> = batteries.iter().filter_map(|field| Some(form.get(field)?.trim() == "1")).collect();
        if !reading.values.is_empty() || rain.is_some() {
            out.push(Heard { part, name, reading, rain, battery_low: (!low.is_empty()).then(|| low.contains(&true)) });
        }
    };
    for (part, name, fields, batteries) in PLACES {
        let fields: Vec<_> = fields.iter().map(|&(measure, field)| (measure, field.to_owned())).collect();
        add(part.into(), name.into(), &fields, None, &batteries.iter().map(|&field| field.to_owned()).collect::<Vec<_>>());
    }
    for (part, name, channels, fields, battery) in CHANNELS {
        for n in 1..=channels {
            let numbered = |field: &str| field.replace('#', &n.to_string());
            let fields: Vec<_> = fields.iter().map(|&(measure, field)| (measure, numbered(field))).collect();
            add(format!("{part}-{n}"), format!("{name} {n}"), &fields, None, &[numbered(battery)]);
        }
    }
    for (part, name, day, year) in GAUGES {
        let total = |field| form.get(field).and_then(|text| value(Measure::Rain, text));
        let rain = total(day).map(|day_um| RainCounters { day_um, year_um: total(year) });
        add(part.into(), name.into(), &[], rain, &[]);
    }
    Some(out)
}

/// A value in the protocol's unit.
fn value(measure: Measure, text: &str) -> Option<i64> {
    let unit = match measure {
        Measure::AirTemperature | Measure::SoilTemperature => Unit::Fahrenheit,
        Measure::Humidity | Measure::SoilMoisture => Unit::Percent,
        Measure::Light => Unit::WattsPerSquareMeter,
        Measure::Rain => Unit::Inches,
        Measure::WindGust => Unit::MilesPerHour,
    };
    unit.read(text)
}
