// SPDX-License-Identifier: MIT OR Apache-2.0
//! Listening to a broker over a real connection. The broker here speaks just enough MQTT 3.1.1.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sensor_server::measure::Measure;
use sensor_server::mqtt;
use sensor_server::network::lock;
use sensor_server::store::{Broker, Store};

/// A store that listens to `topic` at a broker of the test's own.
fn start(topic: &str, login: Option<(String, String)>) -> (Arc<Mutex<Store>>, TcpListener) {
    let broker = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut store = Store::in_memory().unwrap();
    let port = broker.local_addr().unwrap().port();
    store.set_broker(Some(&Broker { host: "127.0.0.1".into(), port, login })).unwrap();
    store.add_topic(topic, None, &[]).unwrap();
    let store = Arc::new(Mutex::new(store));
    let its = store.clone();
    std::thread::spawn(move || tokio::runtime::Runtime::new().unwrap().block_on(mqtt::listen(its)));
    (store, broker)
}

/// One packet: its first byte, and what follows its length.
fn receive(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut head = [0; 2];
    stream.read_exact(&mut head).unwrap();
    assert!(head[1] < 128, "a short packet");
    let mut rest = vec![0; head[1].into()];
    stream.read_exact(&mut rest).unwrap();
    (head[0], rest)
}

fn publish(stream: &mut TcpStream, topic: &str, message: &str, kept: bool) {
    let body = [&(topic.len() as u16).to_be_bytes()[..], topic.as_bytes(), message.as_bytes()].concat();
    stream.write_all(&[&[0x30 | u8::from(kept), body.len() as u8][..], &body].concat()).unwrap();
}

fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn contains(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|window| window == part)
}

#[test]
fn listens_and_comes_back_after_the_connection_ends() {
    let (store, broker) = start("zigbee2mqtt/+", Some(("alice".into(), "example".into())));
    for round in 0..2 {
        let (mut stream, _) = broker.accept().unwrap();
        let (kind, hello) = receive(&mut stream);
        assert_eq!((kind, &hello[2..7]), (0x10, &b"MQTT\x04"[..]));
        assert!(contains(&hello, b"sensor-server-") && contains(&hello, b"alice") && contains(&hello, b"example"));
        stream.write_all(&[0x20, 2, 0, 0]).unwrap();
        let (kind, wants) = receive(&mut stream);
        assert_eq!((kind, &wants[4..]), (0x82, &b"zigbee2mqtt/+\x01"[..]));
        stream.write_all(&[0x90, 3, wants[0], wants[1], 1]).unwrap();
        publish(&mut stream, "zigbee2mqtt/shelf", r#"{"humidity":99}"#, true);
        // Two at once are two readings.
        publish(&mut stream, "zigbee2mqtt/shelf", r#"{"humidity":40}"#, false);
        publish(&mut stream, "zigbee2mqtt/shelf", r#"{"humidity":41}"#, false);
        let kept = || lock(&store).readings(1, 0, i64::MAX, 9).unwrap();
        until("two readings", || kept().len() == (round + 1) * 2);
        let values: Vec<_> = kept().iter().skip(round * 2).map(|reading| reading.values[0]).collect();
        assert_eq!(values, [(Measure::Humidity, 400_000), (Measure::Humidity, 410_000)]);
        assert!(lock(&store).broker_state().unwrap().unwrap().starts_with("connected"));
        assert!(lock(&store).broker_heard_at().unwrap().is_some());
    }
}

#[test]
fn says_that_the_password_is_wrong() {
    let (store, broker) = start("a", Some(("alice".into(), "example".into())));
    let (mut stream, _) = broker.accept().unwrap();
    receive(&mut stream);
    stream.write_all(&[0x20, 2, 0, 5]).unwrap();
    until("a refusal", || lock(&store).broker_state().unwrap().is_some());
    assert_eq!(lock(&store).broker_state().unwrap().unwrap(), "127.0.0.1 refuses the user or the password");
}

#[test]
fn a_broker_outside_the_home_gets_no_connection() {
    let mut store = Store::in_memory().unwrap();
    store.set_broker(Some(&Broker { host: "192.0.2.1".into(), port: 1883, login: None })).unwrap();
    store.add_topic("a", None, &[]).unwrap();
    let store = Arc::new(Mutex::new(store));
    let its = store.clone();
    std::thread::spawn(move || tokio::runtime::Runtime::new().unwrap().block_on(mqtt::listen(its)));
    until("a refusal", || lock(&store).broker_state().unwrap().is_some_and(|state| state.contains("isn't in the home network")));
}
