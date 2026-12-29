// SPDX-License-Identifier: MIT OR Apache-2.0
//! The units that devices use, and the way from each to the protocol's.

use crate::measure::{Measure, divide_half_even};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Celsius,
    Fahrenheit,
    Percent,
    Lux,
    WattsPerSquareMeter,
    Millimeters,
    Inches,
    MetersPerSecond,
    KilometersPerHour,
    MilesPerHour,
}

impl Unit {
    pub const ALL: [Unit; 10] = [
        Unit::Celsius,
        Unit::Fahrenheit,
        Unit::Percent,
        Unit::Lux,
        Unit::WattsPerSquareMeter,
        Unit::Millimeters,
        Unit::Inches,
        Unit::MetersPerSecond,
        Unit::KilometersPerHour,
        Unit::MilesPerHour,
    ];

    /// What an owner types for it.
    pub const fn name(self) -> &'static str {
        match self {
            Unit::Celsius => "c",
            Unit::Fahrenheit => "f",
            Unit::Percent => "%",
            Unit::Lux => "lx",
            Unit::WattsPerSquareMeter => "w/m2",
            Unit::Millimeters => "mm",
            Unit::Inches => "in",
            Unit::MetersPerSecond => "m/s",
            Unit::KilometersPerHour => "km/h",
            Unit::MilesPerHour => "mph",
        }
    }

    pub fn named(name: &str) -> Option<Unit> {
        Unit::ALL.into_iter().find(|unit| unit.name() == name)
    }

    /// Whether a measure can come in this unit.
    pub const fn fits(self, measure: Measure) -> bool {
        match measure {
            Measure::AirTemperature | Measure::SoilTemperature => matches!(self, Unit::Celsius | Unit::Fahrenheit),
            Measure::Humidity | Measure::SoilMoisture => matches!(self, Unit::Percent),
            Measure::Light => matches!(self, Unit::Lux | Unit::WattsPerSquareMeter),
            Measure::Rain => matches!(self, Unit::Millimeters | Unit::Inches),
            Measure::WindGust => matches!(self, Unit::MetersPerSecond | Unit::KilometersPerHour | Unit::MilesPerHour),
        }
    }

    /// The unit that a measure comes in when nobody says.
    pub const fn usual(measure: Measure) -> Unit {
        match measure {
            Measure::AirTemperature | Measure::SoilTemperature => Unit::Celsius,
            Measure::Humidity | Measure::SoilMoisture => Unit::Percent,
            Measure::Light => Unit::Lux,
            Measure::Rain => Unit::Millimeters,
            Measure::WindGust => Unit::MetersPerSecond,
        }
    }

    /// A number in this unit, as a whole number in the protocol's. It is rounded once, half to even. Decimals after the
    /// sixth are dropped first, because they are far finer than any sensor, and some programs send fifteen.
    pub fn read(self, text: &str) -> Option<i64> {
        let millionths = millionths(text.trim())?;
        let (value, by) = match self {
            Unit::Celsius | Unit::Millimeters | Unit::MetersPerSecond => (millionths, 1_000),
            Unit::Fahrenheit => ((millionths - 32_000_000) * 5, 9_000),
            Unit::Percent => (millionths, 100),
            Unit::Lux => (millionths, 1_000_000),
            // A weather station measures lux and divides by 126.7, so this undoes it.
            Unit::WattsPerSquareMeter => (millionths * 1_267, 10_000_000),
            Unit::Inches => (millionths * 25_400, 1_000_000),
            Unit::KilometersPerHour => (millionths, 3_600),
            Unit::MilesPerHour => (millionths * 44_704, 100_000_000),
        };
        divide_half_even(value, by).try_into().ok()
    }
}

fn millionths(text: &str) -> Option<i128> {
    let kept = match text.split_once('.') {
        Some((whole, part)) if part.bytes().all(|b| b.is_ascii_digit()) => format!("{whole}.{}", &part[..part.len().min(6)]),
        _ => text.to_owned(),
    };
    crate::measure::parse_decimal(&kept, 6).map(i128::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_unit() {
        for (unit, text, expect) in [
            (Unit::Celsius, "21.5", 21_500),
            (Unit::Celsius, " -0.0005 ", 0),
            (Unit::Celsius, "21.333333333333332", 21_333),
            (Unit::Fahrenheit, "32", 0),
            (Unit::Fahrenheit, "-4.0", -20_000),
            (Unit::Percent, "44.72", 447_200),
            (Unit::Lux, "1200.5", 1_200),
            (Unit::WattsPerSquareMeter, "100.00", 12_670),
            (Unit::Millimeters, "0.254", 254),
            (Unit::Inches, "0.1", 2_540),
            (Unit::MetersPerSecond, "4.47", 4_470),
            (Unit::KilometersPerHour, "36", 10_000),
            (Unit::MilesPerHour, "10.00", 4_470),
        ] {
            assert_eq!(unit.read(text), Some(expect), "{text} {}", unit.name());
        }
        for text in ["", "unavailable", "unknown", "NaN", "1e3", "21,5", "1.2.3", "21.5 °C", "."] {
            assert_eq!(Unit::Celsius.read(text), None, "{text}");
        }
    }

    #[test]
    fn each_measure_has_its_units() {
        for measure in Measure::ALL {
            assert!(Unit::usual(measure).fits(measure));
        }
        for unit in Unit::ALL {
            assert_eq!(Unit::named(unit.name()), Some(unit));
            assert!(Measure::ALL.into_iter().any(|measure| unit.fits(measure)));
        }
    }
}
