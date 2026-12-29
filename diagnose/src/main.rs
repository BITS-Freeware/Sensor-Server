// SPDX-License-Identifier: MIT OR Apache-2.0
//! Announces what the server announces, with the library's own log, for ten seconds.
use mdns_sd::{ServiceDaemon, ServiceInfo};

fn main() {
    env_logger::Builder::new().parse_filters("trace").init();
    let host = "home-sensors-5e4d3c2b.local.";
    let service = ServiceInfo::new("_home-sensors._tcp.local.", "Trial", host, "", 7118, &[("paths", "v1")][..]);
    let daemon = ServiceDaemon::new().unwrap();
    daemon.register(service.unwrap().enable_addr_auto()).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(10));
}
