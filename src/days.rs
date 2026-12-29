// SPDX-License-Identifier: MIT OR Apache-2.0
//! The exact figures of a day.

use serde_json::{Map, Value, json};

use crate::measure::{Figures, Measure, divide_half_even};
use crate::when::Millis;

/// One measure of one day. `series` holds its readings in order, at least one, all from `start` on and before `end`.
/// For a day that is still running, `end` is now, and a reading may fall on it.
pub fn summarize(measure: Measure, series: &[(Millis, i64)], start: Millis, end: Millis) -> Value {
    let unit = measure.unit();
    let values = || series.iter().map(|&(_, value)| value);
    let mut out = Map::new();
    let mut put = |figure: &str, value: i64| out.insert(format!("{figure}_{unit}"), value.into());
    match measure.figures() {
        Figures::Total => drop(put("total", values().sum())),
        Figures::High => drop(put("high", values().max().unwrap_or_default())),
        Figures::Spread => {
            put("low", values().min().unwrap_or_default());
            put("mean", mean(series, end));
            put("high", values().max().unwrap_or_default());
        }
    }
    let edges = || std::iter::once(start).chain(series.iter().map(|&(at, _)| at)).chain([end]);
    let gap = edges().zip(edges().skip(1)).map(|(a, b)| b - a).max().unwrap_or_default();
    out.insert("longest_gap_s".into(), json!((gap + 999) / 1000));
    out.insert("readings_count".into(), json!(series.len()));
    Value::Object(out)
}

/// The mean by time: each reading stands until the next one, and the last until `end`.
fn mean(series: &[(Millis, i64)], end: Millis) -> i64 {
    let ends = series.iter().skip(1).map(|&(at, _)| at).chain([end]);
    let (mut sum, mut time) = (0_i128, 0_i128);
    for (&(at, value), until) in series.iter().zip(ends) {
        sum += i128::from(value) * i128::from(until - at);
        time += i128::from(until - at);
    }
    match series.last() {
        Some(_) if time > 0 => divide_half_even(sum, time) as i64,
        Some(&(_, value)) => value,
        None => 0,
    }
}
