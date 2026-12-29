// SPDX-License-Identifier: MIT OR Apache-2.0
//! Announces the server on the network over Bonjour, so that an app finds it without an address.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use mdns_sd::{ServiceDaemon, ServiceInfo};

use crate::network::lock;
use crate::store::{self, Store};

const KIND: &str = "_home-sensors._tcp.local.";

/// How soon a new name counts, or a change to whether to announce at all.
const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// Announce the server for as long as its owner wants, and again whenever its name changes.
pub async fn announce(store: Arc<Mutex<Store>>, port: u16) {
    let mut current: Option<(String, Announcement)> = None;
    loop {
        match wanted(&mut lock(&store)) {
            Ok(Some((id, name))) => {
                if current.as_ref().is_none_or(|(announced, _)| *announced != name) {
                    drop(current.take()); // the old name goes before the new one comes
                    match Announcement::new(&id, &name, port) {
                        Ok(new) => current = Some((name, new)),
                        Err(error) => eprintln!("sensor-server: can't announce the server: {error}"),
                    }
                }
            }
            Ok(None) => drop(current.take()),
            Err(error) => eprintln!("sensor-server: {error}"),
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

fn wanted(store: &mut Store) -> store::Result<Option<(String, String)>> {
    Ok(if store.announce()? { Some((store.id()?, store.name()?)) } else { None })
}

/// One announcement, taken back when it is dropped.
struct Announcement {
    daemon: ServiceDaemon,
    service: String,
}

impl Announcement {
    fn new(id: &str, name: &str, port: u16) -> mdns_sd::Result<Announcement> {
        let service = describe(id, name, port)?;
        let announcement = Announcement { daemon: ServiceDaemon::new()?, service: service.get_fullname().to_owned() };
        announcement.daemon.register(service)?;
        Ok(announcement)
    }
}

/// The host is named by the identifier, because the machine's own name often holds a person's.
fn describe(id: &str, name: &str, port: u16) -> mdns_sd::Result<ServiceInfo> {
    let host = format!("home-sensors-{}.local.", &id[..8]);
    Ok(ServiceInfo::new(KIND, label(name), &host, "", port, &[("id", id), ("paths", "v1")][..])?.enable_addr_auto())
}

/// As much of the name as fits: DNS allows 63 bytes.
fn label(name: &str) -> &str {
    &name[..name.floor_char_boundary(63)]
}

impl Drop for Announcement {
    fn drop(&mut self) {
        let wait = Duration::from_millis(500);
        if let Ok(done) = self.daemon.unregister(&self.service) {
            let _ = done.recv_timeout(wait);
        }
        if let Ok(done) = self.daemon.shutdown() {
            let _ = done.recv_timeout(wait);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_the_protocol_asks_and_no_more() {
        let id = "5e4d3c2b-1a09-4f8e-9d7c-6b5a49382716";
        let service = describe(id, "Greenhouse", 7118).unwrap();
        assert_eq!(service.get_fullname(), "Greenhouse._home-sensors._tcp.local.");
        assert_eq!(service.get_hostname(), "home-sensors-5e4d3c2b.local.");
        assert_eq!(service.get_property_val_str("id"), Some(id));
        assert_eq!(service.get_property_val_str("paths"), Some("v1"));
        assert_eq!(service.get_properties().len(), 2);
    }

    #[test]
    fn a_long_name_is_cut_between_letters() {
        assert_eq!(label(&"é".repeat(40)), "é".repeat(31));
        assert_eq!(label("Home Sensors"), "Home Sensors");
    }
}
