// SPDX-License-Identifier: MIT OR Apache-2.0
//! Listens to an MQTT broker at home, such as the one that Zigbee2MQTT or Home Assistant uses. It never publishes.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rumqttc::{AsyncClient, ConnectReturnCode, ConnectionError, Event, MqttOptions, Packet, QoS, SubscribeReasonCode};

use crate::home;
use crate::messages::{self, Topic};
use crate::network::lock;
use crate::store::{Broker, Speaker, Store};
use crate::when;

/// How soon a change by the owner counts.
const LOOK_AGAIN: Duration = Duration::from_secs(5);
/// How long to wait after a connection fails. Each time in a row takes twice as long, up to the second one.
const FIRST_WAIT: Duration = Duration::from_secs(5);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
const KEEP_ALIVE: Duration = Duration::from_secs(30);
/// Zigbee2MQTT keeps a list of all its devices in one message, and a longer message than this ends the connection.
const MOST_PACKET: usize = 16 * 1024 * 1024;

/// What the owner chose.
type Wanted = Option<(Broker, Vec<Topic>)>;

/// Listen for as long as the owner wants, to the broker and the topics that they want.
pub async fn listen(store: Arc<Mutex<Store>>) {
    let mut wait = FIRST_WAIT;
    let mut state = State { store: store.clone(), said: String::new() };
    loop {
        let now = wanted(&store);
        let Some((broker, topics)) = now.clone() else {
            state.said.clear();
            tokio::time::sleep(LOOK_AGAIN).await;
            continue;
        };
        let connected = tokio::select! {
            ended = converse(&store, &broker, &topics, &mut state) => ended,
            () = changed(&store, &now) => {
                wait = FIRST_WAIT;
                continue;
            }
        };
        if connected {
            wait = FIRST_WAIT;
        }
        tokio::select! {
            () = tokio::time::sleep(wait) => wait = (wait * 2).min(LONGEST_WAIT),
            () = changed(&store, &now) => wait = FIRST_WAIT,
        }
    }
}

/// What the running server says of its connection, to the log and to `sensor-server mqtt`, once for each change.
struct State {
    store: Arc<Mutex<Store>>,
    said: String,
}

impl State {
    fn say(&mut self, state: String) {
        if state != self.said {
            eprintln!("sensor-server: MQTT: {state}");
            if let Err(error) = lock(&self.store).set_broker_state(&state) {
                eprintln!("sensor-server: {error}");
            }
            self.said = state;
        }
    }
}

fn wanted(store: &Mutex<Store>) -> Wanted {
    let store = lock(store);
    let both = store.broker().and_then(|broker| Ok((broker, store.topics()?)));
    let (broker, topics) = both.inspect_err(|error| eprintln!("sensor-server: {error}")).ok()?;
    broker.filter(|_| !topics.is_empty()).map(|broker| (broker, topics))
}

async fn changed(store: &Mutex<Store>, from: &Wanted) {
    loop {
        tokio::time::sleep(LOOK_AGAIN).await;
        if wanted(store) != *from {
            return;
        }
    }
}

/// Listen until the connection ends. Whether there was one.
async fn converse(store: &Arc<Mutex<Store>>, broker: &Broker, topics: &[Topic], state: &mut State) -> bool {
    let address = match find(broker).await {
        Ok(address) => address,
        Err(why) => {
            state.say(why);
            return false;
        }
    };
    let (client, mut events) = match lock(store).id() {
        Ok(id) => AsyncClient::new(options(broker, address, &id), topics.len() + 1),
        Err(error) => {
            state.say(error.to_string());
            return false;
        }
    };
    let mut connected = false;
    let mut last = 0;
    loop {
        match events.poll().await {
            Ok(Event::Incoming(Packet::ConnAck(_))) => {
                connected = true;
                state.say(format!("connected to {}", broker.host));
                for topic in topics {
                    if client.try_subscribe(&topic.filter, QoS::AtLeastOnce).is_err() {
                        return connected;
                    }
                }
            }
            Ok(Event::Incoming(Packet::SubAck(answer))) if answer.return_codes.contains(&SubscribeReasonCode::Failure) => {
                state.say(format!("connected to {}, but it refuses a topic", broker.host));
            }
            Ok(Event::Incoming(Packet::Publish(message))) => {
                // A sensor has one reading for each instant, and two messages can come within a millisecond.
                last = when::now().max(last + 1);
                let (store, topics) = (store.clone(), topics.to_vec());
                let kept = tokio::task::spawn_blocking(move || {
                    let heard = messages::read(&topics, &message.topic, &message.payload, message.retain, last);
                    if heard.is_empty() { Ok(0) } else { lock(&store).hear(Speaker::Broker, &heard, last) }
                });
                match kept.await {
                    Ok(Err(error)) => eprintln!("sensor-server: {error}"),
                    Err(error) => eprintln!("sensor-server: a message from the broker: {error}"),
                    Ok(Ok(_)) => {}
                }
            }
            Ok(_) => {}
            Err(error) => {
                state.say(explain(broker, &error));
                return connected;
            }
        }
    }
}

/// The broker's address. The connection isn't encrypted, so it never leaves the home.
async fn find(broker: &Broker) -> Result<IpAddr, String> {
    let host = &broker.host;
    let found = tokio::net::lookup_host((host.as_str(), broker.port)).await.map_err(|error| format!("can't find {host}: {error}"))?;
    let networks = home::own_networks();
    let mut at_home = found.map(|address| address.ip()).filter(|address| home::at_home(*address, &networks));
    at_home.next().ok_or_else(|| format!("{host} isn't in the home network, and the server connects to no other"))
}

fn options(broker: &Broker, address: IpAddr, id: &str) -> MqttOptions {
    let host = if address.is_ipv6() { format!("[{address}]") } else { address.to_string() };
    let mut options = MqttOptions::new(format!("sensor-server-{}", &id[..8]), host, broker.port);
    // A broker that held messages for later would hand them over without their time.
    options.set_clean_session(true).set_keep_alive(KEEP_ALIVE).set_max_packet_size(MOST_PACKET, 64 * 1024);
    if let Some((user, password)) = &broker.login {
        options.set_credentials(user, password);
    }
    options
}

fn explain(broker: &Broker, error: &ConnectionError) -> String {
    let Broker { host, port, .. } = broker;
    match error {
        ConnectionError::ConnectionRefused(ConnectReturnCode::BadUserNamePassword | ConnectReturnCode::NotAuthorized) => {
            format!("{host} refuses the user or the password")
        }
        error => format!("no connection to {host} on port {port}: {error}"),
    }
}
