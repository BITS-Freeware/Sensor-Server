// SPDX-License-Identifier: MIT OR Apache-2.0
//! The answer to each request, apart from the network that carries it.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use unicode_normalization::is_nfc;

use crate::code;
use crate::days::summarize;
use crate::measure::Measure;
use crate::store::{self, MOST_SHARED, Reading, Store};
use crate::when::{self, Millis};

pub const VERSION: &str = "0.1";
/// The most of a request's body that is read.
pub const MOST_BODY: usize = 4096;
const MOST_DAYS: i64 = 400;
const PAGE: usize = 1000;
const SOFTWARE: &str = concat!("Sensor-Server ", env!("CARGO_PKG_VERSION"));

pub struct Request<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    /// What follows `Bearer` in the `Authorization` header.
    pub token: Option<&'a str>,
    /// `None` when it was longer than `MOST_BODY`.
    pub body: Option<&'a [u8]>,
}

#[derive(Debug, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub message: Option<Value>,
}

enum Refused {
    Bad,
    NotPaired,
    WrongSecret,
    NotFound,
    /// The database failed. The app may try again.
    Failed(store::Error),
}

impl From<store::Error> for Refused {
    fn from(error: store::Error) -> Self {
        Refused::Failed(error)
    }
}

type Outcome<T> = Result<T, Refused>;

/// Answer one request at the time `now`.
pub fn answer(store: &mut Store, request: &Request<'_>, now: Millis) -> Answer {
    let (status, code) = match route(store, request, now) {
        Ok(Some(message)) => return Answer { status: 200, message: Some(message) },
        Ok(None) => return Answer { status: 204, message: None },
        Err(Refused::Bad) => (400, "bad_request"),
        Err(Refused::NotPaired) => (401, "not_paired"),
        Err(Refused::WrongSecret) => (403, "code_refused"),
        Err(Refused::NotFound) => (404, "not_found"),
        Err(Refused::Failed(error)) => {
            eprintln!("sensor-server: {error}");
            (503, "busy")
        }
    };
    error(status, code)
}

pub fn error(status: u16, code: &str) -> Answer {
    Answer { status, message: Some(json!({ "format": "error", "version": VERSION, "code": code })) }
}

fn route(store: &mut Store, request: &Request<'_>, now: Millis) -> Outcome<Option<Value>> {
    match (request.method, request.path) {
        ("GET", "/about") => return Ok(Some(json!({ "format": "about", "id": store.id()?, "paths": ["v1"] }))),
        ("POST", "/v1/pair") => return pair(store, request.body, now).map(Some),
        _ => {}
    }
    // The token comes before the address, so a stranger learns nothing from trying addresses.
    let app = store.app_with(request.token.unwrap_or_default())?.ok_or(Refused::NotPaired)?;
    match (request.method, request.path) {
        ("DELETE", "/v1/pair") => {
            store.remove_app(app)?;
            Ok(None)
        }
        ("GET", "/v1/sensors") => sensors(store, now).map(Some),
        ("GET", "/v1/days") => days(store, request.query, now).map(Some),
        ("GET", "/v1/readings") => readings(store, request.query, now).map(Some),
        _ => Err(Refused::NotFound),
    }
}

fn server(store: &mut Store) -> store::Result<Value> {
    Ok(json!({ "id": store.id()?, "name": store.name()?, "software": SOFTWARE }))
}

#[derive(Deserialize)]
struct Pair {
    format: String,
    version: String,
    secret: String,
    client: String,
}

fn pair(store: &mut Store, body: Option<&[u8]>, now: Millis) -> Outcome<Value> {
    let asked: Pair = body.and_then(|body| serde_json::from_slice(body).ok()).ok_or(Refused::Bad)?;
    if asked.format != "pair" || !is_version(&asked.version) || !code::is_secret(&asked.secret) || !is_name(&asked.client) {
        return Err(Refused::Bad);
    }
    let token = store.pair(&asked.secret, &asked.client, now)?.ok_or(Refused::WrongSecret)?;
    Ok(json!({ "format": "paired", "version": VERSION, "token": token, "server": server(store)? }))
}

/// Whether this may name a server, a sensor, or an app: one line of 1 to 100 characters, in Unicode NFC.
pub fn is_name(text: &str) -> bool {
    (1..=100).contains(&text.chars().count()) && !text.chars().any(char::is_control) && is_nfc(text)
}

fn is_version(text: &str) -> bool {
    let number = |part: &str| part.bytes().all(|b| b.is_ascii_digit()) && !part.is_empty() && (part == "0" || !part.starts_with('0'));
    text.split_once('.').is_some_and(|(major, minor)| number(major) && number(minor))
}

fn sensors(store: &mut Store, now: Millis) -> Outcome<Value> {
    let mut out = Map::new();
    for sensor in store.sensors()?.into_iter().filter(|s| s.shared && !s.measures.is_empty()).take(MOST_SHARED) {
        let measures: Vec<&str> = sensor.measures.iter().map(|m| m.name()).collect();
        let mut shown = json!({ "name": sensor.name, "measures": measures });
        if let Some(battery) = sensor.battery {
            shown["battery"] = battery.into();
        }
        if let Some(latest) = store.latest(sensor.number, now)? {
            shown["latest"] = reading(&latest);
        }
        out.insert(sensor.id, shown);
    }
    Ok(json!({ "format": "sensors", "version": VERSION, "server": server(store)?, "now": when::instant(now), "sensors": out }))
}

fn reading(reading: &Reading) -> Value {
    let mut out = Map::new();
    out.insert("at".into(), when::instant(reading.at).into());
    out.extend(reading.values.iter().map(|&(measure, value)| (measure.field().into(), value.into())));
    Value::Object(out)
}

fn days(store: &Store, query: &str, now: Millis) -> Outcome<Value> {
    let query = Query::new(query);
    let (id, name) = (query.one("sensor", is_uuid)?, query.one("zone", |_| true)?);
    let (first, last) = (query.read("start", when::parse_date)?, query.read("end", when::parse_date)?);
    let count = (last - first).get_days().into();
    let zone = when::parse_zone(&name).filter(|_| (0..MOST_DAYS).contains(&count)).ok_or(Refused::Bad)?;
    let number = store.shared_sensor(&id)?.ok_or(Refused::NotFound)?;
    let mut out = Vec::new();
    let mut date = first;
    while date <= last {
        out.extend(day(store, number, date, &zone, now)?);
        date = when::next_day(date);
    }
    Ok(json!({ "format": "days", "version": VERSION, "sensor": id, "zone": name, "days": out }))
}

/// One sensor's day, or `None` if it has no reading.
pub fn day(store: &Store, sensor: i64, date: Date, zone: &TimeZone, now: Millis) -> store::Result<Option<Value>> {
    let (start, end) = (when::day_start(date, zone), when::day_start(when::next_day(date), zone));
    let over = end <= now;
    if start > now {
        return Ok(None);
    }
    let found = store.readings(sensor, start, end.min(now + 1), usize::MAX >> 1)?;
    let mut out = json!({ "on": date.to_string(), "over": over });
    for measure in Measure::ALL {
        let series: Vec<(Millis, i64)> =
            found.iter().filter_map(|r| r.values.iter().find(|(m, _)| *m == measure).map(|&(_, value)| (r.at, value))).collect();
        if !series.is_empty() {
            out[measure.name()] = summarize(measure, &series, start, if over { end } else { now });
        }
    }
    Ok((!found.is_empty()).then_some(out))
}

fn readings(store: &Store, query: &str, now: Millis) -> Outcome<Value> {
    let query = Query::new(query);
    let id = query.one("sensor", is_uuid)?;
    let (start, before) = (query.read("start", when::parse_instant)?, query.read("before", when::parse_instant)?);
    if start > before {
        return Err(Refused::Bad);
    }
    let number = store.shared_sensor(&id)?.ok_or(Refused::NotFound)?;
    let mut found = store.readings(number, start, before.min(now + 1), PAGE + 1)?;
    let next = found.get(PAGE).map(|reading| when::instant(reading.at));
    found.truncate(PAGE);
    let shown: Vec<Value> = found.iter().map(reading).collect();
    let mut out = json!({ "format": "readings", "version": VERSION, "sensor": id, "readings": shown });
    if let Some(next) = next {
        out["next"] = next.into();
    }
    Ok(out)
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(at, b)| match at {
            8 | 13 | 18 | 23 => b == b'-',
            14 => matches!(b, b'4' | b'5'),
            19 => matches!(b, b'8' | b'9' | b'a' | b'b'),
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

/// The parameters in an address. One that is missing, repeated, or malformed is refused, and others are ignored.
struct Query(Vec<(String, String)>);

impl Query {
    fn new(text: &str) -> Query {
        Query(form_urlencoded::parse(text.as_bytes()).into_owned().collect())
    }

    fn read<T>(&self, name: &str, read: impl FnOnce(&str) -> Option<T>) -> Outcome<T> {
        let mut values = self.0.iter().filter(|(key, _)| key == name);
        match (values.next(), values.next()) {
            (Some((_, value)), None) => read(value).ok_or(Refused::Bad),
            _ => Err(Refused::Bad),
        }
    }

    fn one(&self, name: &str, fits: impl FnOnce(&str) -> bool) -> Outcome<String> {
        self.read(name, |value| fits(value).then(|| value.to_owned()))
    }
}
