// SPDX-License-Identifier: MIT OR Apache-2.0
//! The cases in `protocol/tests/`, which every server must pass.

use std::collections::HashMap;
use std::net::Ipv6Addr;

use rusqlite::Connection;
use sensor_server::api::{Answer, Request, answer, day};
use sensor_server::measure::{Correction, Measure};
use sensor_server::messages::{self, Read, Topic};
use sensor_server::store::{Broker, Kept, LATE_AT_MOST, Reading, Speaker, Store};
use sensor_server::units::Unit;
use sensor_server::when::{self, Millis};
use sensor_server::{code, devices, home};
use serde_json::{Value, json};
use tempfile::TempDir;

fn load(name: &str) -> Value {
    let path = format!("{}/protocol/tests/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn list(value: &Value) -> &Vec<Value> {
    value.as_array().unwrap()
}

fn at(value: &Value) -> Millis {
    when::parse_instant(text(value)).unwrap()
}

fn to_reading(value: &Value) -> Reading {
    let values = Measure::ALL.into_iter().filter_map(|measure| Some((measure, value.get(measure.field())?.as_i64()?)));
    Reading { at: at(&value["at"]), values: values.collect() }
}

fn record(store: &mut Store, sensor: i64, readings: &Value) {
    for reading in list(readings).iter().map(to_reading) {
        assert_eq!(store.record(sensor, &reading, reading.at).unwrap(), Kept::Yes);
    }
}

/// A server that holds what `state.json` says. The folder must outlive it.
fn server() -> (Store, TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sensors.db");
    let mut store = Store::open(&path).unwrap();
    let state = load("state");
    store.set("id", text(&state["server"]["id"])).unwrap();
    store.set("name", text(&state["server"]["name"])).unwrap();
    for (id, sensor) in state["sensors"].as_object().unwrap() {
        let measures: Vec<Measure> = list(&sensor["measures"]).iter().map(|m| Measure::named(text(m)).unwrap()).collect();
        let number = store.sensor(id, text(&sensor["name"]), &measures).unwrap();
        store.share_sensor(number, sensor["shared"].as_bool().unwrap()).unwrap();
        store.set_battery(number, sensor.get("battery").map(|battery| battery == "low")).unwrap();
        record(&mut store, number, &sensor["readings"]);
    }
    // The server makes its own identifiers, so nothing but a test gives it one.
    Connection::open(path).unwrap().execute("UPDATE sensors SET id = source", []).unwrap();
    (store, folder)
}

fn ask(store: &mut Store, method: &str, target: &str, token: Option<&str>, body: Option<&[u8]>, now: Millis) -> Answer {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    answer(store, &Request { method, path, query, token, body: Some(body.unwrap_or_default()) }, now)
}

fn pair(store: &mut Store, now: Millis) -> String {
    store.show_secret("7KQ2M9XA", now).unwrap();
    let body = json!({ "format": "pair", "version": "0.1", "secret": "7KQ2M9XA", "client": "x" }).to_string();
    text(&ask(store, "POST", "/v1/pair", None, Some(body.as_bytes()), now).message.unwrap()["token"]).to_owned()
}

#[test]
fn conversations() {
    let software = &load("state")["server"]["software"];
    for conversation in list(&load("exchanges")["conversations"]) {
        let (mut store, _folder) = server();
        let mut tokens: HashMap<String, String> = HashMap::new();
        for step in list(&conversation["steps"]) {
            let name = format!("{}: {}", conversation["name"], step["name"]);
            let now = at(&step["now"]);
            if let Some(secret) = step.get("secret") {
                store.show_secret(text(secret), now).unwrap();
            }
            let token: Option<String> = match step.get("token") {
                Some(saved) => Some(tokens[text(saved)].clone()),
                None => step.get("bearer").map(|bearer| text(bearer).to_owned()),
            };
            let body = step.get("body").map(Value::to_string);
            let body = body.as_deref().map(str::as_bytes);
            let mut given = ask(&mut store, text(&step["method"]), text(&step["path"]), token.as_deref(), body, now);
            if let Some(message) = &mut given.message {
                if let Some(saves) = step.get("saves_token") {
                    let token = text(&message["token"]).to_owned();
                    assert_eq!(token.len(), 43, "{name}");
                    tokens.insert(text(saves).to_owned(), token);
                    message["token"] = "*".into();
                }
                if message.get("server").is_some() {
                    message["server"]["software"] = software.clone();
                }
            }
            let expect = Answer { status: step["status"].as_u64().unwrap() as u16, message: step.get("answer").cloned() };
            assert_eq!(given, expect, "{name}");
        }
    }
}

#[test]
fn days() {
    for case in list(&load("days")["cases"]) {
        let mut store = Store::in_memory().unwrap();
        let sensor = store.sensor("test", "Test", &Measure::ALL).unwrap();
        record(&mut store, sensor, &case["readings"]);
        let zone = when::parse_zone(text(&case["zone"])).unwrap();
        let mut date = when::parse_date(text(&case["start"])).unwrap();
        let mut given = Vec::new();
        while date <= when::parse_date(text(&case["end"])).unwrap() {
            given.extend(day(&store, sensor, date, &zone, at(&case["now"])).unwrap());
            date = when::next_day(date);
        }
        assert_eq!(Value::Array(given), case["days"], "{}", case["name"]);
    }
}

#[test]
fn codes_and_links() {
    let cases = load("codes");
    for case in list(&cases["codes"]) {
        let hash = data_encoding::HEXLOWER.decode(text(&case["certificate_sha256"]).as_bytes()).unwrap();
        assert!(code::is_secret(text(&case["secret"])));
        assert_eq!(code::make(&hash.try_into().unwrap(), text(&case["secret"])), text(&case["code"]), "{}", case["name"]);
    }
    for case in list(&cases["links"]) {
        let addresses: Vec<String> = list(&case["addresses"]).iter().map(|address| text(address).to_owned()).collect();
        // Two links may write one address differently, and mean the same. One that a newer server adds to isn't ours.
        let means = |link: &str| {
            let query = link.strip_prefix("home-sensors://pair?").unwrap().to_owned();
            let all = form_urlencoded::parse(query.as_bytes()).into_owned();
            all.filter(|(name, _)| name == "code" || name == "at").collect::<Vec<_>>()
        };
        assert_eq!(means(&code::link(text(&case["code"]), &addresses)), means(text(&case["link"])));
    }
    assert!((0..1000).all(|_| code::is_secret(&code::new_secret())));
}

#[test]
fn who_is_at_home() {
    for case in list(&load("addresses")) {
        let networks = case.get("interfaces").map(|networks| list(networks).clone()).unwrap_or_default();
        let own: Vec<(Ipv6Addr, u8)> = networks
            .iter()
            .filter_map(|network| {
                let (address, length) = text(network).split_once('/')?;
                Some((address.parse().ok()?, length.parse().ok()?))
            })
            .collect();
        // The system gives an address without its interface.
        let address = text(&case["address"]).split('%').next().unwrap().parse().unwrap();
        assert_eq!(home::at_home(address, &own), case["at_home"], "{}", case["name"]);
    }
}

#[test]
fn every_reading_comes_once_across_pages() {
    let mut store = Store::in_memory().unwrap();
    let sensor = store.sensor("test", "Test", &[Measure::Humidity]).unwrap();
    store.share_sensor(sensor, true).unwrap();
    let id = store.sensors().unwrap()[0].id.clone();
    let first = when::parse_instant("2027-01-01T00:00:00.000Z").unwrap();
    for n in 0..2001 {
        let at = first + n * 60_000;
        store.record(sensor, &Reading { at, values: vec![(Measure::Humidity, n)] }, at).unwrap();
    }
    let token = pair(&mut store, first);
    let (mut seen, mut start, mut pages) = (Vec::new(), Some(when::instant(first)), 0);
    while let Some(from) = start {
        let path = format!("/v1/readings?sensor={id}&start={from}&before=2027-02-01T00:00:00.000Z");
        let page = ask(&mut store, "GET", &path, Some(&token), None, first + LATE_AT_MOST).message.unwrap();
        seen.extend(list(&page["readings"]).iter().map(|reading| reading["humidity_ppm"].as_i64().unwrap()));
        start = page.get("next").map(|next| text(next).to_owned());
        pages += 1;
    }
    assert_eq!((seen, pages), ((0..2001).collect(), 3));
}

#[test]
fn a_new_correction_leaves_earlier_readings_alone() {
    let mut store = Store::in_memory().unwrap();
    let sensor = store.sensor("test", "Test", &[Measure::AirTemperature]).unwrap();
    let mut measured = |at| {
        store.record(sensor, &Reading { at, values: vec![(Measure::AirTemperature, 21_000)] }, at).unwrap();
        store.correct(sensor, Measure::AirTemperature, Correction { scale_ppm: 1_000_000, offset: -500 }).unwrap();
        store.latest(sensor, at).unwrap().unwrap().values[0].1
    };
    assert_eq!((measured(1000), measured(2000)), (21_000, 20_500));
    let kept: Vec<i64> = store.readings(sensor, 0, 3000, 9).unwrap().iter().map(|reading| reading.values[0].1).collect();
    assert_eq!(kept, [21_000, 20_500]);
}

#[test]
fn what_a_broken_sensor_or_a_wrong_clock_says_is_not_kept() {
    let mut store = Store::in_memory().unwrap();
    let sensor = store.sensor("test", "Test", &Measure::ALL).unwrap();
    let now = when::parse_instant("2027-04-10T09:00:00.000Z").unwrap();
    let mut kept = |at, values: &[(Measure, i64)]| store.record(sensor, &Reading { at, values: values.to_vec() }, now).unwrap();
    let fine = (Measure::Humidity, 480_000);
    assert_eq!(kept(now, &[(Measure::SoilTemperature, -127_000)]), Kept::Nothing);
    assert_eq!(kept(now, &[]), Kept::Nothing);
    assert_eq!(kept(now - LATE_AT_MOST, &[fine]), Kept::WrongTime);
    assert_eq!(kept(now + 2 * 86_400_000, &[fine]), Kept::WrongTime);
    assert_eq!(kept(now + 1 - LATE_AT_MOST, &[fine]), Kept::Yes);
    // The good value stays when the one beside it is bad, and a second report of the same instant adds to the first.
    assert_eq!(kept(now, &[(Measure::SoilTemperature, -127_000), fine]), Kept::Yes);
    assert_eq!(kept(now, &[(Measure::SoilTemperature, 9_000)]), Kept::Yes);
    assert_eq!(store.latest(sensor, now).unwrap().unwrap().values, [(Measure::SoilTemperature, 9_000), fine]);
}

#[test]
fn a_device_is_one_sensor_however_often_it_reports() {
    let mut store = Store::in_memory().unwrap();
    let first = store.sensor("a", "Probe", &[Measure::Humidity]).unwrap();
    store.rename_sensor(first, "Greenhouse").unwrap();
    let before = store.sensors().unwrap().remove(0);
    assert_eq!(store.sensor("a", "Probe", &[Measure::AirTemperature]).unwrap(), first);
    let after = store.sensors().unwrap().remove(0);
    assert_eq!((after.id, after.name.as_str(), after.shared), (before.id, "Greenhouse", false));
    assert_eq!(after.measures, [Measure::AirTemperature, Measure::Humidity]);
}

#[test]
fn at_most_256_sensors_are_shared() {
    let mut store = Store::in_memory().unwrap();
    let shared: Vec<bool> = (0..257)
        .map(|n| {
            let sensor = store.sensor(&n.to_string(), "Test", &[Measure::Humidity]).unwrap();
            store.share_sensor(sensor, true).unwrap()
        })
        .collect();
    assert_eq!(shared.iter().filter(|&&shared| shared).count(), 256);
    assert!(!shared[256]);
    assert!(store.share_sensor(1, true).unwrap(), "sharing one again changes nothing, and is no error");
}

#[test]
fn only_this_user_can_read_the_file_and_it_survives_a_restart() {
    use std::os::unix::fs::PermissionsExt;
    let (mut store, folder) = server();
    let token = pair(&mut store, 0);
    for entry in std::fs::read_dir(folder.path()).unwrap() {
        let entry = entry.unwrap();
        assert_eq!(entry.metadata().unwrap().permissions().mode() & 0o777, 0o600, "{:?}", entry.path());
    }
    let id = store.id().unwrap();
    drop(store);
    let mut store = Store::open(&folder.path().join("sensors.db")).unwrap();
    assert_eq!(store.id().unwrap(), id);
    assert!(store.app_with(&token).unwrap().is_some());
    let file = std::fs::read(folder.path().join("sensors.db")).unwrap();
    assert!(!file.windows(token.len()).any(|part| part == token.as_bytes()), "the token itself is never kept");
}

#[test]
fn a_newer_file_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sensors.db");
    drop(Store::open(&path).unwrap());
    Connection::open(&path).unwrap().pragma_update(None, "user_version", 99).unwrap();
    assert!(Store::open(&path).is_err());
}

#[test]
fn devices_send_readings_in() {
    for conversation in list(&load("devices")["conversations"]) {
        let mut store = Store::in_memory().unwrap();
        let path = devices::path(&store.add_device("Balcony").unwrap());
        for step in list(&conversation["steps"]) {
            let name = format!("{}: {}", conversation["name"], step["name"]);
            let body = match step.get("form") {
                Some(form) => {
                    let fields = form.as_object().unwrap().iter().map(|(field, value)| (field, text(value)));
                    form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish()
                }
                None => step["body"].to_string(),
            };
            let request = Request { method: "POST", path: &path, query: "", token: None, body: Some(body.as_bytes()) };
            let given = devices::answer(&mut store, &request, at(&step["now"]));
            assert_eq!(given.status, step["status"], "{name}");
            if let Some(answer) = step.get("answer") {
                assert_eq!(given.message.as_ref(), Some(answer), "{name}");
            }
            assert_eq!(all_readings(&store), step["sensors"], "{name}");
        }
    }
}

/// Every sensor by its name. None is shared before its owner says so.
fn all_readings(store: &Store) -> Value {
    let sensors = store.sensors().unwrap().into_iter().map(|sensor| {
        assert!(!sensor.shared, "{}", sensor.name);
        let readings = store.readings(sensor.number, 0, i64::MAX, 100).unwrap();
        (sensor.name, readings.iter().map(to_json).collect())
    });
    Value::Object(sensors.collect())
}

fn to_json(reading: &Reading) -> Value {
    let mut out = json!({ "at": when::instant(reading.at) });
    for (measure, value) in &reading.values {
        out[measure.field()] = (*value).into();
    }
    out
}

#[test]
fn a_device_needs_its_own_address() {
    let mut store = Store::in_memory().unwrap();
    let path = devices::path(&store.add_device("Balcony").unwrap());
    let body = br#"{"humidity_ppm":480000}"#;
    let status = |method, path: &str, store: &mut Store| {
        devices::answer(store, &Request { method, path, query: "", token: None, body: Some(body) }, 1000).status
    };
    assert_eq!(status("POST", &path, &mut store), 200);
    assert_eq!(status("POST", &format!("{path}/"), &mut store), 200);
    assert_eq!(status("GET", &path, &mut store), 404);
    assert_eq!(status("POST", &path[..path.len() - 1], &mut store), 404);
    assert_eq!(status("POST", "/v1/in/", &mut store), 404);
    assert_eq!(status("GET", "/about", &mut store), 404);
    assert_eq!(store.devices().unwrap()[0].heard_at, Some(1000));
    assert!(store.remove_device(1).unwrap());
    assert_eq!(status("POST", &path, &mut store), 404);
    assert_eq!(store.sensors().unwrap().len(), 1, "its sensors stay");
    store.add_device("Another").unwrap();
    assert_eq!(store.devices().unwrap()[0].number, 2, "a number is never used again");
}

#[test]
fn one_device_adds_at_most_64_sensors() {
    let mut store = Store::in_memory().unwrap();
    let path = devices::path(&store.add_device("Balcony").unwrap());
    let reports: Vec<Value> = (0..70).map(|n| json!({ "sensor": format!("s{n}"), "humidity_ppm": 1 })).collect();
    let body = Value::Array(reports).to_string();
    let request = Request { method: "POST", path: &path, query: "", token: None, body: Some(body.as_bytes()) };
    for _ in 0..2 {
        assert_eq!(devices::answer(&mut store, &request, 1000).message, Some(json!({ "kept": 64, "dropped": 6 })));
    }
    assert_eq!(store.sensors().unwrap().len(), 64);
}

#[test]
fn a_new_device_carries_on_as_the_old_sensor() {
    let mut store = Store::in_memory().unwrap();
    let old = store.sensor("1/a", "Greenhouse", &[Measure::Humidity, Measure::Light]).unwrap();
    let new = store.sensor("1/b", "b", &[Measure::Humidity]).unwrap();
    let id = store.sensors().unwrap()[0].id.clone();
    store.correct(new, Measure::Humidity, Correction { scale_ppm: 1_000_000, offset: 5 }).unwrap();
    for (sensor, at, value) in [(old, 1000, 1), (old, 2000, 2), (new, 2000, 3), (new, 3000, 4)] {
        store.record(sensor, &Reading { at, values: vec![(Measure::Humidity, value)] }, at).unwrap();
    }
    assert!(!store.replace_sensor(old, old).unwrap());
    assert!(!store.replace_sensor(old, 99).unwrap());
    assert!(store.replace_sensor(old, new).unwrap());
    let sensors = store.sensors().unwrap();
    assert_eq!(sensors.len(), 1);
    assert_eq!((&sensors[0].id, sensors[0].name.as_str(), sensors[0].source.as_str()), (&id, "Greenhouse", "1/b"));
    assert_eq!(sensors[0].measures, [Measure::Humidity]);
    assert_eq!(store.correction(old, Measure::Humidity).unwrap().offset, 5);
    let kept: Vec<i64> = store.readings(old, 0, 9000, 9).unwrap().iter().map(|reading| reading.values[0].1).collect();
    assert_eq!(kept, [1, 2, 9], "the old sensor's own reading wins at an instant that both have");
    assert_eq!(store.sensor("1/b", "b", &[]).unwrap(), old);
    assert!(store.delete_sensor(old).unwrap());
    assert!(store.sensors().unwrap().is_empty() && store.readings(old, 0, 9000, 9).unwrap().is_empty());
}

#[test]
fn a_broker_passes_readings_on() {
    for conversation in list(&load("mqtt")["conversations"]) {
        let mut store = Store::in_memory().unwrap();
        for topic in list(&conversation["topics"]) {
            let reads = topic.get("read").map(|reads| list(reads).clone()).unwrap_or_default();
            let reads: Vec<Read> = reads
                .iter()
                .map(|read| Read {
                    measure: Measure::named(text(&read["measure"])).unwrap(),
                    field: read.get("field").map(|field| text(field).to_owned()),
                    unit: Unit::named(text(&read["unit"])).unwrap(),
                })
                .collect();
            store.add_topic(text(&topic["topic"]), topic.get("sensor").map(text), &reads).unwrap();
        }
        let topics = store.topics().unwrap();
        for step in list(&conversation["steps"]) {
            let name = format!("{}: {}", conversation["name"], step["name"]);
            let message = step.get("text").map_or_else(|| step["message"].to_string(), |message| text(message).to_owned());
            let kept = step.get("kept").is_some_and(|kept| kept == true);
            let now = at(&step["now"]);
            let heard = messages::read(&topics, text(&step["topic"]), message.as_bytes(), kept, now);
            store.hear(Speaker::Broker, &heard, now).unwrap();
            assert_eq!(all_readings(&store), step["sensors"], "{name}");
        }
    }
}

#[test]
fn the_broker_and_its_topics_are_remembered() {
    let mut store = Store::in_memory().unwrap();
    assert!(store.broker().unwrap().is_none());
    let login = Some(("alice".to_owned(), "example".to_owned()));
    store.set_broker(Some(&Broker { host: "localhost".into(), port: 1884, login })).unwrap();
    assert_eq!(store.broker().unwrap().unwrap().login.unwrap().0, "alice");
    store.set_broker(Some(&Broker { host: "localhost".into(), port: 1883, login: None })).unwrap();
    assert!(store.broker().unwrap().unwrap().login.is_none(), "another broker never gets the last one's password");
    let read = Read { measure: Measure::Rain, field: Some("rain".into()), unit: Unit::Inches };
    let number = store.add_topic("a/#", Some("Gauge"), std::slice::from_ref(&read)).unwrap();
    assert_eq!(store.topics().unwrap(), [Topic { number, filter: "a/#".into(), sensor: Some("Gauge".into()), reads: vec![read] }]);
    assert!(store.remove_topic(number).unwrap() && !store.remove_topic(number).unwrap());
    store.set_broker(None).unwrap();
    assert!(store.broker().unwrap().is_none() && store.topics().unwrap().is_empty());
}

#[test]
fn a_file_from_the_first_version_is_brought_along() {
    let (mut store, folder) = server();
    let id = store.id().unwrap();
    drop(store);
    let path = folder.path().join("sensors.db");
    let old = Connection::open(&path).unwrap();
    old.execute_batch("DROP TABLE topic_reads; DROP TABLE topics; PRAGMA user_version = 1").unwrap();
    drop(old);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.id().unwrap(), id);
    assert!(store.add_topic("a", None, &[]).is_ok());
}

#[test]
fn a_broker_adds_at_most_256_sensors() {
    let mut store = Store::in_memory().unwrap();
    store.add_topic("#", None, &[]).unwrap();
    let topics = store.topics().unwrap();
    let mut hear = |n: i64| {
        let heard = messages::read(&topics, &format!("a/{n}"), br#"{"humidity":40}"#, false, 1000 + n);
        store.hear(Speaker::Broker, &heard, 1000 + n).unwrap()
    };
    assert_eq!((0..260).map(&mut hear).sum::<usize>(), 256);
    assert_eq!(hear(0), 1, "one that is there already goes on");
}
