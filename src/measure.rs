// SPDX-License-Identifier: MIT OR Apache-2.0
//! What can be measured, in which unit, and within which limits.

/// What a day says of a measure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Figures {
    /// The lowest, the mean by time, and the highest.
    Spread,
    /// The sum.
    Total,
    /// The highest.
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Measure {
    AirTemperature,
    SoilTemperature,
    Humidity,
    SoilMoisture,
    Light,
    Rain,
    WindGust,
}

impl Measure {
    pub const ALL: [Measure; 7] = [
        Measure::AirTemperature,
        Measure::SoilTemperature,
        Measure::Humidity,
        Measure::SoilMoisture,
        Measure::Light,
        Measure::Rain,
        Measure::WindGust,
    ];

    /// The measure's name in the protocol.
    pub const fn name(self) -> &'static str {
        match self {
            Measure::AirTemperature => "air_temperature",
            Measure::SoilTemperature => "soil_temperature",
            Measure::Humidity => "humidity",
            Measure::SoilMoisture => "soil_moisture",
            Measure::Light => "light",
            Measure::Rain => "rain",
            Measure::WindGust => "wind_gust",
        }
    }

    pub const fn unit(self) -> &'static str {
        match self {
            Measure::AirTemperature | Measure::SoilTemperature => "mdegc",
            Measure::Humidity | Measure::SoilMoisture => "ppm",
            Measure::Light => "lx",
            Measure::Rain => "um",
            Measure::WindGust => "mm_per_s",
        }
    }

    /// Its field in a reading, which is also its column in the database.
    pub const fn field(self) -> &'static str {
        match self {
            Measure::AirTemperature => "air_temperature_mdegc",
            Measure::SoilTemperature => "soil_temperature_mdegc",
            Measure::Humidity => "humidity_ppm",
            Measure::SoilMoisture => "soil_moisture_ppm",
            Measure::Light => "light_lx",
            Measure::Rain => "rain_um",
            Measure::WindGust => "wind_gust_mm_per_s",
        }
    }

    pub const fn figures(self) -> Figures {
        match self {
            Measure::Rain => Figures::Total,
            Measure::WindGust => Figures::High,
            _ => Figures::Spread,
        }
    }

    /// The least and the greatest value that a working sensor gives.
    pub const fn limits(self) -> (i64, i64) {
        match self {
            Measure::AirTemperature | Measure::SoilTemperature => (-95_000, 100_000),
            Measure::Humidity | Measure::SoilMoisture => (0, 1_000_000),
            Measure::Light => (0, 300_000),
            Measure::Rain => (0, 100_000_000),
            Measure::WindGust => (0, 150_000),
        }
    }

    /// Whether a working sensor can give this value.
    pub fn allows(self, value: i64) -> bool {
        let (least, greatest) = self.limits();
        (least..=greatest).contains(&value)
    }

    /// The unit that people read, and how many digits the protocol's unit adds behind its decimal point.
    pub const fn for_people(self) -> (&'static str, usize) {
        match self {
            Measure::AirTemperature | Measure::SoilTemperature => ("°C", 3),
            Measure::Humidity | Measure::SoilMoisture => ("%", 4),
            Measure::Light => ("lx", 0),
            Measure::Rain => ("mm", 3),
            Measure::WindGust => ("m/s", 3),
        }
    }

    pub fn named(name: &str) -> Option<Measure> {
        Measure::ALL.into_iter().find(|measure| measure.name() == name)
    }
}

/// The owner's correction for one measure of one sensor: the value times `scale_ppm` parts per million, plus `offset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Correction {
    pub scale_ppm: i64,
    pub offset: i64,
}

impl Correction {
    pub const NONE: Correction = Correction { scale_ppm: 1_000_000, offset: 0 };

    /// The corrected value, rounded once, half to even. A share can't pass its ends, so there it stops at them: a probe
    /// that reads 99 percent and is 2 percent low means full, and isn't broken.
    pub fn apply(self, measure: Measure, value: i64) -> i64 {
        let exact = i128::from(value) * i128::from(self.scale_ppm) + i128::from(self.offset) * 1_000_000;
        let value = divide_half_even(exact, 1_000_000).clamp(i64::MIN.into(), i64::MAX.into()) as i64;
        match measure {
            Measure::Humidity | Measure::SoilMoisture => value.clamp(0, 1_000_000),
            Measure::Light | Measure::Rain | Measure::WindGust => value.max(0),
            Measure::AirTemperature | Measure::SoilTemperature => value,
        }
    }
}

/// `value / by`, rounded once to a whole number. A half goes to the even one.
pub fn divide_half_even(value: i128, by: i128) -> i128 {
    let (whole, rest) = (value.div_euclid(by), value.rem_euclid(by));
    match (rest * 2).cmp(&by) {
        std::cmp::Ordering::Less => whole,
        std::cmp::Ordering::Greater => whole + 1,
        std::cmp::Ordering::Equal => whole + whole.rem_euclid(2),
    }
}

/// `-0.5` with three digits is -500. More digits than that are refused, and not rounded.
pub fn parse_decimal(text: &str, digits: usize) -> Option<i64> {
    let (sign, size) = match text.strip_prefix('-') {
        Some(size) => (-1, size),
        None => (1, text.strip_prefix('+').unwrap_or(text)),
    };
    let (whole, part) = size.split_once('.').unwrap_or((size, ""));
    let all = [whole, part].concat();
    let fits = !whole.is_empty() && part.len() <= digits && all.len() <= 15 && all.bytes().all(|b| b.is_ascii_digit());
    let value: i64 = fits.then(|| format!("{all:0<width$}", width = whole.len() + digits).parse().ok()).flatten()?;
    Some(sign * value)
}

/// The other way: -500 with three digits is `-0.5`.
pub fn decimal(value: i64, digits: usize) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let all = format!("{:0>width$}", value.unsigned_abs(), width = digits + 1);
    let (whole, part) = all.split_at(all.len() - digits);
    format!("{sign}{whole}.{part}").trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_go_to_the_even_number() {
        for (value, expect) in [(3, 2), (5, 2), (-3, -2), (-5, -2), (7, 4), (1, 0), (-1, 0)] {
            assert_eq!(divide_half_even(value, 2), expect, "{value} / 2");
        }
    }

    #[test]
    fn decimals() {
        for (text, digits, value, back) in [
            ("-0.5", 3, -500, "-0.5"),
            ("+21.250", 3, 21_250, "21.25"),
            ("100", 0, 100, "100"),
            ("0", 3, 0, "0"),
            ("0", 0, 0, "0"),
            ("1.02", 6, 1_020_000, "1.02"),
            ("30", 4, 300_000, "30"),
        ] {
            assert_eq!(parse_decimal(text, digits), Some(value), "{text}");
            assert_eq!(decimal(value, digits), back);
        }
        for (text, digits) in
            [("", 3), ("-", 3), (".5", 3), ("0.0005", 3), ("1.5", 0), ("1,5", 3), ("--1", 3), ("1e3", 3), ("9999999999999999", 0)]
        {
            assert_eq!(parse_decimal(text, digits), None, "{text}");
        }
    }

    #[test]
    fn corrections() {
        let half_a_degree_high = Correction { scale_ppm: 1_000_000, offset: -500 };
        assert_eq!(half_a_degree_high.apply(Measure::AirTemperature, 21_000), 20_500);
        let twice = Correction { scale_ppm: 2_000_000, offset: 0 };
        assert_eq!(twice.apply(Measure::SoilMoisture, 700_000), 1_000_000);
        assert_eq!(twice.apply(Measure::SoilTemperature, 60_000), 120_000, "past its limits, so it isn't kept");
        assert_eq!(Correction { scale_ppm: 1_000_000, offset: -90 }.apply(Measure::Light, 50), 0);
        for measure in Measure::ALL {
            assert_eq!(Correction::NONE.apply(measure, 7), 7);
            assert_eq!(Measure::named(measure.name()), Some(measure));
            assert_eq!(measure.field(), format!("{}_{}", measure.name(), measure.unit()));
        }
    }
}
