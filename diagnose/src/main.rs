// SPDX-License-Identifier: MIT OR Apache-2.0
//! Announces what the server announces, under the name it is given, with the library's own log, for ten seconds.
//! With a number after the name, it first becomes the user of that number.
use mdns_sd::{ServiceDaemon, ServiceInfo};

fn main() {
    env_logger::Builder::new().parse_filters("trace").init();
    let mut words = std::env::args().skip(1);
    let name = words.next().unwrap();
    if let Some(user) = words.next() {
        // SAFETY: setuid takes a number and touches no memory of ours.
        assert_eq!(unsafe { libc::setuid(user.parse().unwrap()) }, 0);
    }
    let host = format!("{name}.local.");
    let service = ServiceInfo::new("_home-sensors._tcp.local.", &name, &host, "", 7118, &[("paths", "v1")][..]);
    let daemon = ServiceDaemon::new().unwrap();
    daemon.register(service.unwrap().enable_addr_auto()).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(10));
}
