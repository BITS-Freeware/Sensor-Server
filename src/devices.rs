// SPDX-License-Identifier: MIT OR Apache-2.0
//! What devices send in. `protocol/devices.md` is the authority.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::{Answer, Request, error, is_name};
use crate::ecowitt;
use crate::measure::Measure;
use crate::store::{Heard, Reading, Speaker, Store};
use crate::when::{self, Millis};

/// The most of a report that is read.
pub const MOST_BODY: usize = 64 * 1024;
const MOST_READINGS: usize = 500;
const ADDRESS: &str = "/v1/in/";

/// Where a device with this key sends its readings.
pub fn path(key: &str) -> String {
    format!("{ADDRESS}{key}")
}

/// Answer one request from a device at the time `now`.
pub fn answer(store: &mut Store, request: &Request<'_>, now: Millis) -> Answer {
    // Some gateways add a slash to the address that their owner typed.
    let key = request.path.strip_prefix(ADDRESS).map(|key| key.trim_end_matches('/')).unwrap_or_default();
    let done = store.device_with(key).and_then(|device| {
        let Some(device) = device.filter(|_| request.method == "POST") else { return Ok(error(404, "not_found")) };
        let Some(heard) = request.body.and_then(|body| read(body, &device.name, now)) else { return Ok(error(400, "bad_request")) };
        let kept = store.hear(Speaker::Device(&device), &heard, now)?;
        Ok(Answer { status: 200, message: Some(json!({ "kept": kept, "dropped": heard.len() - kept })) })
    });
    done.unwrap_or_else(|failed| {
        eprintln!("sensor-server: {failed}");
        error(503, "busy")
    })
}

/// What a report says, or `None` if it makes no sense.
fn read(body: &[u8], device: &str, now: Millis) -> Option<Vec<Heard>> {
    let first = body.iter().find(|byte| !byte.is_ascii_whitespace())?;
    if !matches!(first, b'{' | b'[') {
        return ecowitt::read(body, now);
    }
    reports(body, device, now)
}

/// What one report in JSON says, or a list of them. `name` is what to call a device that is one sensor.
pub fn reports(body: &[u8], name: &str, now: Millis) -> Option<Vec<Heard>> {
    let reports = match serde_json::from_slice(body).ok()? {
        Value::Array(reports) => reports,
        report => vec![report],
    };
    if reports.is_empty() || reports.len() > MOST_READINGS {
        return None;
    }
    reports.into_iter().map(|report| to_heard(report, name, now)).collect()
}

#[derive(Deserialize)]
struct Report {
    sensor: Option<String>,
    at: Option<String>,
    battery: Option<Battery>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Battery {
    Ok,
    Low,
}

fn to_heard(report: Value, device: &str, now: Millis) -> Option<Heard> {
    let report: Report = serde_json::from_value(report).ok()?;
    let at = report.at.map_or(Some(now), |at| when::parse_instant(&at))?;
    let part = report.sensor.unwrap_or_default();
    if !part.is_empty() && !is_name(&part) {
        return None;
    }
    let mut values = Vec::new();
    for measure in Measure::ALL {
        if let Some(value) = report.rest.get(measure.field()) {
            values.push((measure, value.as_i64()?));
        }
    }
    let name = if part.is_empty() { device.to_owned() } else { part.clone() };
    let battery_low = report.battery.map(|battery| battery == Battery::Low);
    (!values.is_empty()).then_some(Heard { part, name, reading: Reading { at, values }, rain: None, battery_low })
}
